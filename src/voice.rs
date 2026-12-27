//! 音声入力。cpal で録音し、whisper.cpp(whisper-rs で埋め込み)で文字にする。
//! モデルは1つだけ(large-v3-turbo)。なければ音声入力は使えない。

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

const MODEL_FILE: &str = "ggml-large-v3-turbo.bin";
pub const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin";
const WHISPER_RATE: u32 = 16_000;
const LANGUAGE: &str = "ja";

// ---- モデルの置き場(仮置き。あとで変える) ----

pub fn models_dir() -> PathBuf {
    crate::config::config_dir().join("models")
}

pub fn model_path() -> PathBuf {
    models_dir().join(MODEL_FILE)
}

pub fn model_installed() -> bool {
    model_path().is_file()
}

// ---- モデルの取得と削除 ----

/// `url` を `dest` にダウンロードする。`.part` に書いて、完了したら名前を変える。
/// サイズが Content-Length と合わなければ失敗にする。
pub fn download(url: &str, dest: &Path) -> Result<u64, String> {
    let dir = dest.parent().ok_or("Invalid destination")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = dest.with_extension("part");
    let result = fetch(url, &part).and_then(|n| {
        std::fs::rename(&part, dest)
            .map(|_| n)
            .map_err(|e| format!("{}: {e}", dest.display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part); // 失敗したら壊れたファイルを残さない
    }
    result
}

fn fetch(url: &str, part: &Path) -> Result<u64, String> {
    let resp = ureq::get(url)
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;
    let total: Option<u64> = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let mut reader = resp.into_body().into_reader();
    let mut file = std::fs::File::create(part).map_err(|e| format!("{}: {e}", part.display()))?;

    let mut buf = vec![0u8; 256 * 1024];
    let mut done: u64 = 0;
    let mut last_pct = u64::MAX;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Download interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("{}: {e}", part.display()))?;
        done += n as u64;
        match total {
            Some(t) if t > 0 => {
                let pct = done * 100 / t;
                if pct != last_pct {
                    eprint!("\r{pct:>3}%  {} / {} MB", done >> 20, t >> 20);
                    last_pct = pct;
                }
            }
            _ => eprint!("\r{} MB", done >> 20),
        }
    }
    eprintln!();
    file.flush().map_err(|e| e.to_string())?;
    if let Some(t) = total {
        if t != done {
            return Err(format!("Size mismatch: expected {t} bytes, got {done}"));
        }
    }
    Ok(done)
}

pub fn remove_model() -> Result<bool, String> {
    let p = model_path();
    if !p.is_file() {
        return Ok(false);
    }
    std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(true)
}

// ---- 録音 ----

pub struct Recorder {
    stream: cpal::Stream,
    buf: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

fn push_mono<T>(data: &[T], channels: usize, buf: &Mutex<Vec<f32>>)
where
    T: Sample,
    f32: FromSample<T>,
{
    let Ok(mut b) = buf.lock() else { return };
    for frame in data.chunks(channels.max(1)) {
        let sum: f32 = frame.iter().map(|&s| f32::from_sample(s)).sum();
        b.push(sum / frame.len() as f32);
    }
}

pub fn start_recording() -> Result<Recorder, String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("入力デバイス(マイク)が見つかりません")?;
    let config = device
        .default_input_config()
        .map_err(|e| format!("マイクの設定を取得できません: {e}"))?;
    let rate = config.sample_rate() as u32;
    let channels = config.channels() as usize;
    let format = config.sample_format();
    let buf = Arc::new(Mutex::new(Vec::<f32>::new()));
    let err_fn = |e: cpal::Error| eprintln!("録音エラー: {e}");

    let b = buf.clone();
    let stream = match format {
        SampleFormat::F32 => device.build_input_stream(
            config.into(),
            move |d: &[f32], _: &_| push_mono(d, channels, &b),
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config.into(),
            move |d: &[i16], _: &_| push_mono(d, channels, &b),
            err_fn,
            None,
        ),
        SampleFormat::I32 => device.build_input_stream(
            config.into(),
            move |d: &[i32], _: &_| push_mono(d, channels, &b),
            err_fn,
            None,
        ),
        other => return Err(format!("未対応のサンプル形式です: {other}")),
    }
    .map_err(|e| format!("録音を開始できません(マイクの許可を確認してください): {e}"))?;
    stream
        .play()
        .map_err(|e| format!("録音を開始できません: {e}"))?;
    Ok(Recorder { stream, buf, rate })
}

impl Recorder {
    /// 録音を止めて、16kHz モノラルの f32 を返す。
    pub fn stop(self) -> Vec<f32> {
        drop(self.stream);
        let raw = self.buf.lock().map(|b| b.clone()).unwrap_or_default();
        resample(&raw, self.rate, WHISPER_RATE)
    }
}

/// 区間の平均で間引く(簡易なローパスを兼ねる)。
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (input.len() as f64 / ratio) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let start = (i as f64 * ratio) as usize;
        let end = (((i + 1) as f64 * ratio) as usize)
            .min(input.len())
            .max(start + 1);
        let slice = &input[start.min(input.len() - 1)..end];
        out.push(slice.iter().sum::<f32>() / slice.len() as f32);
    }
    out
}

/// 録音に、音がほとんど入っているか。無音だと whisper が幻覚を出すので弾く。
pub fn has_voice(samples: &[f32]) -> bool {
    let min_len = (WHISPER_RATE / 3) as usize; // 0.3秒
    samples.len() >= min_len && samples.iter().any(|s| s.abs() > 0.01)
}

// ---- 文字起こし ----

pub fn load_model() -> Result<WhisperContext, String> {
    let path = model_path();
    if !path.is_file() {
        return Err("モデルがありません。`memm model pull` で取得してください".to_string());
    }
    whisper_rs::install_logging_hooks(); // whisper.cpp / ggml のログを止める
    WhisperContext::new_with_params(
        path.to_str().ok_or("Invalid model path")?,
        WhisperContextParameters::default(),
    )
    .map_err(|e| format!("モデルを読み込めません: {e}"))
}

pub fn transcribe(ctx: &WhisperContext, samples: &[f32]) -> Result<String, String> {
    let mut state = ctx.create_state().map_err(|e| e.to_string())?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(LANGUAGE));
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    state
        .full(params, samples)
        .map_err(|e| format!("文字起こしに失敗しました: {e}"))?;
    let text: String = state.as_iter().map(|s| s.to_string()).collect();
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_duration() {
        let input = vec![0.5f32; 48_000]; // 1秒 @48kHz
        let out = resample(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
        // 44.1kHz など割り切れない比でも長さがほぼ合う
        let out = resample(&vec![0.0; 44_100], 44_100, 16_000);
        assert!((out.len() as i64 - 16_000).abs() <= 1);
        assert_eq!(resample(&[], 48_000, 16_000).len(), 0);
        assert_eq!(resample(&[0.1, 0.2], 16_000, 16_000), vec![0.1, 0.2]);
    }

    #[test]
    fn resample_averages_blocks() {
        let out = resample(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0], 48_000, 16_000);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 1.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn voice_detection() {
        assert!(!has_voice(&vec![0.0; 16_000])); // 無音
        assert!(!has_voice(&vec![0.5; 100])); // 短すぎる
        assert!(has_voice(&vec![0.5; 16_000]));
    }

    /// 1回だけ応答するローカルサーバー。`declared` は Content-Length、`sent` は実際に送る長さ。
    fn serve_once(declared: usize, sent: usize) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
            );
            s.write_all(head.as_bytes()).unwrap();
            let _ = s.write_all(&vec![7u8; sent]);
        });
        (port, t)
    }

    #[test]
    fn download_from_local_server() {
        let (port, t) = serve_once(300_000, 300_000);
        let dir = std::env::temp_dir().join(format!("memm-dl-ok-{port}"));
        let dest = dir.join("m.bin");
        let n = download(&format!("http://127.0.0.1:{port}/m.bin"), &dest).unwrap();
        assert_eq!(n, 300_000);
        assert_eq!(std::fs::read(&dest).unwrap(), vec![7u8; 300_000]);
        assert!(!dest.with_extension("part").exists());
        let _ = t.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncated_download_leaves_nothing() {
        let (port, t) = serve_once(300_000, 100_000); // 途中で切れる
        let dir = std::env::temp_dir().join(format!("memm-dl-ng-{port}"));
        let dest = dir.join("m.bin");
        assert!(download(&format!("http://127.0.0.1:{port}/m.bin"), &dest).is_err());
        assert!(!dest.exists(), "壊れたモデルが残ってはいけない");
        assert!(!dest.with_extension("part").exists());
        let _ = t.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 実物のモデルで文字起こしできるか。`cargo test -- --ignored` で、環境変数を渡して実行する。
    /// MEMM_TEST_MODEL: モデルのパス / MEMM_TEST_WAV: 16kHz モノラル f32 の WAV
    #[test]
    #[ignore]
    fn transcribe_real_model() {
        let model = std::env::var("MEMM_TEST_MODEL").unwrap();
        let wav = std::fs::read(std::env::var("MEMM_TEST_WAV").unwrap()).unwrap();
        let pos = wav.windows(4).position(|w| w == b"data").unwrap();
        let samples: Vec<f32> = wav[pos + 8..]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        whisper_rs::install_logging_hooks();
        let ctx = WhisperContext::new_with_params(&model, WhisperContextParameters::default())
            .unwrap();
        let t = std::time::Instant::now();
        let text = transcribe(&ctx, &samples).unwrap();
        println!("RESULT: {text}  ({:.1}s)", t.elapsed().as_secs_f32());
        assert!(!text.is_empty());
    }
}
