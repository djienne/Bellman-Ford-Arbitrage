use crate::{
    config::{Config, LocalTiming},
    engine::{Diagnostic, Engine, Input, InputKind},
    market::Universe,
    paper::Account,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub observer_only: bool,
    pub run_id: String,
    pub created_utc_ns: u64,
    pub config: Config,
    pub universe: Universe,
    pub initial_accounts: Option<Vec<Account>>,
    pub source_version: String,
    pub cpu_quota: String,
    #[serde(default)]
    pub raw_metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper_epoch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predecessor_run_id: Option<String>,
}
fn is_false(v: &bool) -> bool {
    !*v
}
#[derive(Serialize, Deserialize)]
pub struct Record {
    pub input: Input,
    pub completed_ns: u64,
    pub events: Vec<Value>,
}

/// Format 6 stores hub-backed frames as central references and runs model 5;
/// format 7 stores them the same way and runs model 6, format 8 runs model 7.
pub fn model_of(format: u32) -> u32 {
    if format >= 7 { format - 1 } else { format.min(5) }
}

fn record_bytes(record: &Record, format: u32) -> Result<Vec<u8>> {
    let mut stored = serde_json::to_value(record)?;
    if format >= 6 {
        if let InputKind::Frame { text } = &record.input.event {
            // Invalid frame text is evidence too. Keep it verbatim for the engine on replay.
            let frame = serde_json::from_str::<Value>(text).ok();
            if let Some(reference) = frame.as_ref().and_then(|v| v.get("_hub")) {
                stored["input"]["event"]["text"] = serde_json::to_string(&serde_json::json!({"_hub_ref":reference}))?.into();
            }
        }
    }
    Ok(serde_json::to_vec(&stored)?)
}

/// Run journals retain decisions and receipt clocks; raw public frames live once
/// in the 90-day central archive. A missing event blocks replay explicitly; recovery
/// after an unclean stop uses the last minute summary instead (see `recover`).
#[derive(Default)]
struct ArchiveReader {
    cache: std::collections::VecDeque<(String, std::collections::HashMap<String, String>)>,
}
impl ArchiveReader {
    fn hydrate(&mut self, event: &mut InputKind) -> Result<()> {
        let InputKind::Frame { text } = event else { return Ok(()) };
        if !text.starts_with("{\"_hub_ref\":") { return Ok(()) }
        // An incomplete raw frame can begin with the same prefix as a stored reference.
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return Ok(());
        };
        let reference = &value["_hub_ref"];
        let partition = reference["partition"].as_str().context("missing archive partition")?;
        let id = reference["event_id"].as_str().context("missing archive event ID")?;
        let at = reference["received_ns"].as_u64().context("missing archive receipt clock")?;
        let minute = at / 60_000_000_000 * 60_000_000_000;
        let key = format!("{partition}:{minute}");
        if !self.cache.iter().any(|(k, _)| k == &key) {
            let origin = std::env::var("HL_ARCHIVE_HTTP").context("HL_ARCHIVE_HTTP required to replay central references")?;
            let partition = partition.to_string();
            // Replay also runs inside Tokio during recovery. Resolve on a separate
            // thread using the already installed async client, without nesting runtimes.
            let frames = std::thread::spawn(move || -> Result<std::collections::HashMap<String, String>> {
                tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
                    let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;
                    let url = format!("{}/events", origin.trim_end_matches('/'));
                    let query = [("partition", partition), ("minute_ns", minute.to_string())];
                    let (mut backoff, mut waited) = (1, 0);
                    loop {
                        let error = match client.get(&url).query(&query).send().await.and_then(|r| r.error_for_status()) {
                            Ok(response) => return Ok(response.json().await?),
                            Err(e) => e,
                        };
                        // A hub that is still starting (DNS/refused) or overloaded (timeout/5xx)
                        // is waited for, like metadata discovery; anything else, or ~10 min
                        // of unavailability, fails as before.
                        let transient = error.is_connect() || error.is_timeout()
                            || error.status().is_some_and(|s| s.is_server_error());
                        if !transient || waited >= 600 {
                            return Err(error.into());
                        }
                        eprintln!("central archive unavailable; retry in {backoff}s: {error}");
                        tokio::time::sleep(Duration::from_secs(backoff)).await;
                        waited += backoff;
                        backoff = (backoff * 2).min(30);
                    }
                })
            }).join().map_err(|_| anyhow::anyhow!("archive reader thread failed"))??;
            self.cache.push_back((key.clone(), frames));
            if self.cache.len() > 128 { self.cache.pop_front(); }
        }
        *text = self.cache.iter().find(|(k, _)| k == &key).and_then(|(_, v)| v.get(id))
            .with_context(|| format!("canonical event {id} in {partition} unavailable or expired; replay is incomplete"))?.clone();
        Ok(())
    }
}

#[cfg(test)]
mod central_tests {
    use super::*;

    #[test]
    fn references_reconstruct_exact_frames_and_preserve_consumer_clocks() {
        let original = serde_json::json!({"channel":"bbo","data":{"coin":"@107","time":1,
            "bbo":[{"px":"100.01","sz":"123456789.25"},{"px":"101","sz":"2"}]},
            "_hub":{"event_id":"session:1","partition":"events/@107/bbo/2026-10-01/00","received_ns":1}}).to_string();
        let record = Record { input: Input { sequence: 1, generation: 1, receipt_ns: 99,
            receipt_utc_ns: 101, process_ns: 103, hot_started_ns: 104, hot_done_ns: 105,
            event: InputKind::Frame { text: original.clone() } }, completed_ns: 106, events: vec![] };
        let bytes = record_bytes(&record, 6).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("123456789.25"));
        let mut restored: Record = serde_json::from_slice(&bytes).unwrap();
        let key = "events/@107/bbo/2026-10-01/00:0".to_string();
        let mut reader = ArchiveReader::default();
        reader.cache.push_back((key.clone(), std::collections::HashMap::from([("session:1".into(), original.clone())])));
        reader.hydrate(&mut restored.input.event).unwrap();
        assert_eq!(serde_json::to_value(&restored).unwrap(), serde_json::to_value(&record).unwrap());
        reader.cache.clear();
        reader.cache.push_back((key, std::collections::HashMap::new()));
        let mut missing: Record = serde_json::from_slice(&bytes).unwrap();
        assert!(reader.hydrate(&mut missing.input.event).unwrap_err().to_string().contains("unavailable or expired"));
        let mut incomplete_reference = InputKind::Frame { text: r#"{"_hub_ref":{}}"#.into() };
        assert!(reader.hydrate(&mut incomplete_reference).unwrap_err().to_string().contains("missing archive partition"));
        let legacy: Record = serde_json::from_slice(&record_bytes(&record, 5).unwrap()).unwrap();
        assert!(matches!(legacy.input.event, InputKind::Frame { text } if text == original));
    }

    #[test]
    fn archive_fetch_waits_for_a_hub_that_is_still_starting() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        // Nothing listens for 0.5 s, so the first request is refused, as when bellman
        // starts before the hub container.
        let hub = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
            let (mut stream, _) = listener.accept().unwrap();
            let (mut request, mut buf) = (Vec::new(), [0; 1024]);
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 { break }
                request.extend_from_slice(&buf[..n]);
            }
            let body = serde_json::json!({"session:1": "{\"channel\":\"bbo\"}"}).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        std::env::set_var("HL_ARCHIVE_HTTP", format!("http://127.0.0.1:{port}"));
        let mut event = InputKind::Frame { text: serde_json::json!({"_hub_ref":{"event_id":"session:1",
            "partition":"events/@107/bbo/2026-10-01/00","received_ns":1}}).to_string() };
        ArchiveReader::default().hydrate(&mut event).unwrap();
        assert!(matches!(event, InputKind::Frame { text } if text == "{\"channel\":\"bbo\"}"));
        hub.join().unwrap();
    }
}
enum WriteItem {
    Record(Record),
    Summary(Value),
    Finish(Value),
}
pub struct Journal {
    tx: mpsc::SyncSender<WriteItem>,
    failed: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<Result<()>>>,
    pub dir: PathBuf,
}
pub fn size(path: &Path) -> Result<u64> {
    let mut n = 0;
    for e in fs::read_dir(path)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            n += size(&e.path())?
        } else if t.is_file() {
            n += e.metadata()?.len();
        }
    }
    Ok(n)
}
/// Closed segments are stored zstd-compressed; the newest segment of a run stays
/// plain, so live appends, truncated-tail recovery and `last_record` never meet
/// compressed data. Level 3 measured 7.8x (format 6) and 10.2x (format 5) in 0.4 s
/// per hourly segment on one core; in the screener (bind mount, 1 CPU) encoding took
/// a median 5 s, up to 45 s (2026-11). Level 19 reaches 14x but needs ~90 s inside the
/// screener's 1-CPU quota and would perturb the processing delays it records;
/// recompress old runs offline if the extra space is ever needed.
const SEGMENT_ZSTD_LEVEL: i32 = 3;

/// Compress one closed segment to `<name>.zst`, verify the round trip byte for
/// byte, then delete the original. Returns bytes saved; on error the plain
/// segment is untouched and no temporary file remains.
pub fn compress_segment(plain: &Path) -> Result<u64> {
    let packed = PathBuf::from(format!("{}.zst", plain.display()));
    let tmp = PathBuf::from(format!("{}.zst.tmp", plain.display()));
    let result = (|| -> Result<u64> {
        let mut encoder = zstd::stream::write::Encoder::new(File::create(&tmp)?, SEGMENT_ZSTD_LEVEL)?;
        std::io::copy(&mut File::open(plain)?, &mut encoder)?;
        encoder.finish()?.sync_all()?;
        let mut original = BufReader::new(File::open(plain)?);
        std::io::copy(
            &mut zstd::stream::read::Decoder::new(File::open(&tmp)?)?,
            &mut SameAs(&mut original),
        )?;
        ensure!(original.fill_buf()?.is_empty(), "compressed copy is shorter than {}", plain.display());
        let saved = fs::metadata(plain)?.len().saturating_sub(fs::metadata(&tmp)?.len());
        fs::rename(&tmp, &packed)?;
        fs::remove_file(plain)?;
        Ok(saved)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Write sink that fails unless every byte equals the next byte of the reader.
struct SameAs<'a, R: Read>(&'a mut R);
impl<R: Read> Write for SameAs<'_, R> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut expected = vec![0; buf.len()];
        self.0.read_exact(&mut expected)?;
        if expected != buf {
            return Err(std::io::Error::other("compressed copy differs from original"));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn open_segment(path: &Path) -> Result<Box<dyn BufRead>> {
    let file = File::open(path)?;
    Ok(if path.extension().is_some_and(|e| e == "zst") {
        Box::new(BufReader::new(zstd::stream::read::Decoder::new(file)?))
    } else {
        Box::new(BufReader::new(file))
    })
}

/// One-off migration: compress every closed segment under `root`, keeping the
/// newest segment of each run plain. Run it with the screener stopped.
pub fn compact(root: &Path) -> Result<()> {
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type()?.is_dir() {
                dirs.push(e.path());
            } else if name.starts_with("events-") && name.ends_with(".zst.tmp") {
                fs::remove_file(e.path())?; // left by an interrupted compression
            }
        }
        let files = event_files(&dir).with_context(|| dir.display().to_string())?;
        let Some((_, closed)) = files.split_last() else { continue };
        let (mut before, mut saved) = (0, 0);
        for p in closed.iter().filter(|p| p.extension().is_some_and(|x| x == "jsonl")) {
            before += fs::metadata(p)?.len();
            saved += compress_segment(p)?;
        }
        if before > 0 {
            println!("{}: {} MB -> {} MB", dir.display(), before / 1_000_000, (before - saved) / 1_000_000);
        }
    }
    Ok(())
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = BufWriter::new(File::create(&tmp)?);
    serde_json::to_writer_pretty(&mut f, value)?;
    f.write_all(b"\n")?;
    f.flush()?;
    f.get_ref().sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}
impl Journal {
    pub fn open(root: &Path, manifest: Manifest) -> Result<Self> {
        fs::create_dir_all(root)?;
        let used = size(root)?;
        if used + serde_json::to_vec_pretty(&manifest)?.len() as u64 + 1025
            >= manifest.config.record_limit_bytes
        {
            fs::write(
                root.join("RECORDING_LIMIT_REACHED"),
                "Insufficient recording space for a new segment; existing evidence preserved.\n",
            )?;
            anyhow::bail!("recording limit reached before manifest");
        }
        let dir = root.join(&manifest.run_id);
        fs::create_dir(&dir)?;
        write_json(&dir.join("manifest.json"), &manifest)?;
        // UTC can step backwards. Recovery follows a durable pointer, never a
        // timestamp-sorted directory after migration from older recordings.
        let current = root.join("current.json");
        let old_pointer = fs::metadata(&current).map(|m| m.len()).unwrap_or(0);
        write_json(&current, &manifest.run_id)?;
        let used =
            used + fs::metadata(dir.join("manifest.json"))?.len() + fs::metadata(&current)?.len()
                - old_pointer;
        let (tx, rx) = mpsc::sync_channel(manifest.config.channel_capacity);
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        let destination = dir.clone();
        let handle = thread::spawn(move || {
            let result = writer(&destination, &manifest, used, rx);
            if let Err(e) = &result {
                eprintln!("recording failed: {e:#}");
                if e.to_string().contains("recording limit") {
                    let _=fs::write(destination.parent().unwrap().join("RECORDING_LIMIT_REACHED"),"Recording limit reached; preserve evidence. Resolve storage before restarting.\n");
                }
                flag.store(true, Ordering::Release);
            }
            result
        });
        Ok(Self {
            tx,
            failed,
            handle: Some(handle),
            dir,
        })
    }
    fn send(&self, item: WriteItem) -> Result<()> {
        ensure!(
            !self.failed.load(Ordering::Acquire),
            "recording worker failed"
        );
        self.tx
            .try_send(item)
            .context("recording overflow/disconnected: incomplete segment")
    }
    pub fn record(&self, r: Record) -> Result<()> {
        self.send(WriteItem::Record(r))
    }
    pub fn summary(&self, v: Value) -> Result<()> {
        self.send(WriteItem::Summary(v))
    }
    pub fn finish(mut self, v: Value) -> Result<()> {
        let sent = self
            .tx
            .send(WriteItem::Finish(v))
            .context("writer failed before shutdown");
        let joined = self
            .handle
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("writer panicked"))?;
        sent?;
        joined
    }
}
/// Bytes a finished background compression saved; failures keep the plain segment.
fn joined(handle: Option<thread::JoinHandle<Result<u64>>>) -> u64 {
    let Some(h) = handle else { return 0 };
    h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("panicked"))).unwrap_or_else(|e| {
        eprintln!("segment compression skipped, plain copy kept: {e:#}");
        0
    })
}

fn writer(
    dir: &Path,
    manifest: &Manifest,
    mut total: u64,
    rx: mpsc::Receiver<WriteItem>,
) -> Result<()> {
    let cfg = &manifest.config;
    let mut terminal = None;
    let mut part = 0;
    let mut bytes = 0;
    let mut first_ns = 0;
    let mut flushed = Instant::now();
    let mut compressing: Option<thread::JoinHandle<Result<u64>>> = None;
    let open = |n| -> Result<BufWriter<File>> {
        Ok(BufWriter::new(
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(format!("events-{n:05}.jsonl")))?,
        ))
    };
    let mut out = open(part)?;
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(WriteItem::Record(r)) => {
                let mut line = record_bytes(&r, manifest.format)?;
                line.push(b'\n');
                ensure!(
                    total + line.len() as u64 + 1024 <= cfg.record_limit_bytes,
                    "recording limit reached; segment incomplete"
                );
                if bytes > 0
                    && (bytes + line.len() as u64 > cfg.rotate_bytes
                        || r.input.process_ns.saturating_sub(first_ns)
                            >= cfg.rotate_secs * 1_000_000_000)
                {
                    out.flush()?;
                    out.get_ref().sync_all()?;
                    part += 1;
                    out = open(part)?;
                    // Off the writer thread: inline encoding outlasted the record channel
                    // (overflow 2026-11-10; timings at SEGMENT_ZSTD_LEVEL). `total` counted the
                    // segment uncompressed; compression is optional and never stops the recorder.
                    total = total.saturating_sub(joined(compressing.take()));
                    let plain = dir.join(format!("events-{:05}.jsonl", part - 1));
                    compressing = Some(thread::spawn(move || {
                        let t = Instant::now();
                        let saved = compress_segment(&plain);
                        eprintln!("{}: compressed in {:.1}s", plain.display(), t.elapsed().as_secs_f64());
                        saved
                    }));
                    bytes = 0;
                    first_ns = r.input.process_ns;
                }
                out.write_all(&line)?;
                let has_events = !r.events.is_empty();
                terminal = if matches!(r.input.event, InputKind::Stop { .. }) {
                    Some(r)
                } else {
                    None
                };
                bytes += line.len() as u64;
                total += line.len() as u64;
                if has_events || flushed.elapsed() >= Duration::from_secs(1) {
                    out.flush()?;
                    out.get_ref().sync_data()?;
                    flushed = Instant::now();
                }
            }
            Ok(WriteItem::Summary(mut v)) => {
                v["recording_total_bytes"] = total.into();
                v["recording_parts"] = (part + 1).into();
                out.flush()?;
                out.get_ref().sync_data()?;
                let p = dir.join("status.json");
                let old = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                let bytes = serde_json::to_vec_pretty(&v)?.len() as u64 + 1;
                ensure!(
                    total + bytes + 1024 < cfg.record_limit_bytes,
                    "recording limit reached before summary"
                );
                write_json(&p, &v)?;
                total = total - old + bytes;
            }
            Ok(WriteItem::Finish(v)) => {
                out.flush()?;
                out.get_ref().sync_all()?;
                if manifest.format >= 3 && v["recording_complete"] == true {
                    validate_checkpoint(
                        manifest,
                        &v,
                        terminal
                            .as_ref()
                            .context("clean shutdown lacks Stop record")?,
                    )?;
                }
                ensure!(
                    total + serde_json::to_vec_pretty(&v)?.len() as u64 + 1025
                        < cfg.record_limit_bytes,
                    "recording limit reached before final report"
                );
                write_json(&dir.join("final.json"), &v)?;
                joined(compressing.take()); // After final.json: a kill here keeps a clean stop.
                return Ok(());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                out.flush()?;
                out.get_ref().sync_data()?;
                flushed = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                out.flush()?;
                out.get_ref().sync_all()?;
                anyhow::bail!("owner exited without clean journal close")
            }
        }
    }
}

/// By default, replay uses the tape's recorded assumptions and starting accounts.
#[derive(Default)]
pub struct ReplayOptions {
    pub verify: bool,
    pub latency_ms: Option<Vec<u64>>,
    pub quote_age_ms: Option<u64>,
    pub depth_age_ms: Option<u64>,
    pub diagnostic: Option<Diagnostic>,
    pub execution_model: Option<u32>,
    pub local_timing: Option<LocalTiming>,
}

impl ReplayOptions {
    pub fn is_counterfactual(&self) -> bool {
        self.latency_ms.is_some()
            || self.quote_age_ms.is_some()
            || self.depth_age_ms.is_some()
            || self.diagnostic.is_some()
            || self.execution_model.is_some()
            || self.local_timing.is_some()
    }
}

pub fn replay(dir: &Path, latencies: Option<Vec<u64>>, verify: bool) -> Result<Engine> {
    let options = ReplayOptions { latency_ms: latencies, verify, ..Default::default() };
    replay_with_options(dir, options)
}

pub fn replay_with_options(dir: &Path, options: ReplayOptions) -> Result<Engine> {
    let alternative = options.is_counterfactual();
    let model = options.execution_model;
    ensure!(
        model.is_none_or(|m| matches!(m, 3..=12)),
        "execution model must be 3 through 12"
    );
    ensure!(
        !options.verify || !alternative,
        "verification requires recorded assumptions and no forced entry"
    );
    let m: Manifest =
        serde_json::from_reader(BufReader::new(File::open(dir.join("manifest.json"))?))?;
    ensure!(matches!(m.format, 1..=13), "unsupported recording format");
    let mut cfg = m.config;
    if let Some(t) = options.local_timing {
        ensure!(model.is_none_or(|v| v >= 9), "local timing requires model 9 or later");
        cfg.local_timing = Some(t);
    } else if model.is_some_and(|v| v < 9) {
        cfg.local_timing = None;
    }
    let counterfactual_model = model.unwrap_or_else(|| model_of(m.format).max(if cfg.local_timing.is_some() { 9 } else { 4 }));
    ensure!(counterfactual_model != 9 || cfg.local_timing.is_some(), "model 9 requires local timing samples");
    if let Some(ms) = options.quote_age_ms {
        cfg.quote_age_ms = ms;
    }
    if let Some(ms) = options.depth_age_ms {
        cfg.depth_age_ms = ms;
    }
    if let Some(ls) = options.latency_ms {
        cfg.latency_ms = ls;
    }
    let initial = if alternative {
        None
    } else {
        m.initial_accounts
    };
    let mut engine = if m.observer_only {
        ensure!(
            !alternative && initial.as_ref().is_some_and(Vec::is_empty),
            "observer tape cannot create paper accounts"
        );
        Engine::scanner(cfg, m.universe)?
    } else {
        Engine::new(cfg, m.universe, initial)?
    };
    engine.legacy_shadow = m.format == 1 && !alternative;
    engine.model_version = if alternative {
        counterfactual_model
    } else {
        model_of(m.format)
    };
    if !alternative {
        engine.paper_epoch = m.paper_epoch;
        engine.predecessor_run_id = m.predecessor_run_id;
    }
    if let Some(d) = &options.diagnostic {
        ensure!(
            engine.routes.iter().any(|r| r.id == d.route),
            "unknown diagnostic route"
        );
        ensure!(
            d.amount > rust_decimal::Decimal::ZERO && d.amount <= engine.config.starting_usdc,
            "invalid diagnostic amount"
        );
    }
    engine.diagnostic = options.diagnostic;
    let mut hot = crate::hot::Core::new(&engine.universe, &engine.routes, &engine.config);
    let mut rates = Vec::with_capacity(engine.routes.len());
    let files = event_files(dir)?;
    let mut available = 0;
    let mut checkpointed = false;
    let mut archive = ArchiveReader::default();
    for (fi, path) in files.iter().enumerate() {
        let mut reader = open_segment(path)?;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            if !line.ends_with('\n') {
                ensure!(fi + 1 == files.len(), "truncated middle segment");
                eprintln!("incomplete final journal line ignored; recovery uses durable prefix");
                break;
            }
            let mut rec: Record = serde_json::from_str(&line).context("corrupt journal record")?;
            archive.hydrate(&mut rec.input.event)?;
            if alternative {
                while let Some(at) = engine
                    .deadline()
                    .filter(|d| (*d).max(available) <= rec.input.process_ns)
                {
                    let now = at.max(available);
                    let tick = Input {
                        sequence: engine.last_sequence + 1,
                        generation: engine.generation,
                        receipt_ns: now,
                        receipt_utc_ns: 0,
                        process_ns: now,
                        hot_started_ns: 0,
                        hot_done_ns: 0,
                        event: InputKind::Clock,
                    };
                    let mut events = engine.step(&tick)?;
                    engine.complete_step(&tick, now, &mut events)?;
                    trace(&events);
                    available = now;
                }
                rec.input.sequence = engine.last_sequence + 1;
            }
            let mut events = if rec.input.hot_done_ns > 0 {
                let signal = crate::hot::normalize(
                    &rec.input.event,
                    &engine.universe,
                    rec.input.generation,
                    rec.input.receipt_ns,
                );
                hot.evaluate(signal, rec.input.hot_started_ns, &mut rates);
                engine.step_hot(&rec.input, &rates)?
            } else {
                engine.step(&rec.input)?
            };
            engine.complete_step(&rec.input, rec.completed_ns, &mut events)?;
            if alternative {
                trace(&events);
            }
            available = rec.completed_ns;
            if options.verify {
                if let Some(c) = rec
                    .events
                    .iter()
                    .find(|v| v["type"] == "account_checkpoint")
                {
                    ensure!(
                        *c == checkpoint(&m.run_id, &engine),
                        "terminal account checkpoint differs from replay"
                    );
                    events.push(c.clone());
                    checkpointed = true;
                }
                ensure!(
                    events == rec.events,
                    "replay divergence at sequence {}",
                    rec.input.sequence
                );
            }
            if matches!(rec.input.event, crate::engine::InputKind::Frame { .. }) {
                engine
                    .stats
                    .receipt_to_decision
                    .record(rec.completed_ns.saturating_sub(rec.input.receipt_ns));
                engine
                    .stats
                    .processing
                    .record(rec.completed_ns.saturating_sub(rec.input.process_ns));
            }
        }
    }
    if options.verify {
        // Segment names stay contiguous if trailing segments are lost, so a clean recording
        // must reach its terminal checkpoint; any other run verifies only its durable prefix.
        let clean = File::open(dir.join("final.json")).ok()
            .and_then(|f| serde_json::from_reader::<_, Value>(BufReader::new(f)).ok())
            .is_some_and(|v| v["recording_complete"] == true);
        ensure!(!clean || checkpointed, "clean recording ends before its terminal checkpoint: journal incomplete");
        eprintln!(
            "verified through sequence {}{}",
            engine.last_sequence,
            if checkpointed { ", the terminal checkpoint" } else { "; no clean stop, so this is the durable prefix" }
        );
    }
    Ok(engine)
}

/// Counterfactual replays print account outcomes to stderr; the report holds only end state.
fn trace(events: &[Value]) {
    for v in events.iter().filter(|v| {
        matches!(v["type"].as_str(), Some("reserved" | "order_rejected" | "attempt_ended" | "assumed_cancelled" | "execution_unresolved"))
    }) {
        eprintln!("{v}");
    }
}

/// Ordered segments of one run: `events-NNNNN.jsonl` or its compressed
/// `events-NNNNN.jsonl.zst`. A crash between rename and delete in
/// `compress_segment` leaves both; the plain original is then used.
pub fn event_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut parts = std::collections::BTreeMap::new();
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("events-") else { continue };
        let (index, plain) = match (rest.strip_suffix(".jsonl"), rest.strip_suffix(".jsonl.zst")) {
            (Some(i), _) => (i.to_string(), true),
            (_, Some(i)) => (i.to_string(), false),
            _ => continue,
        };
        let slot = parts.entry(index).or_insert_with(|| p.clone());
        if plain {
            *slot = p;
        }
    }
    let files: Vec<PathBuf> = parts.into_values().collect();
    for (n, p) in files.iter().enumerate() {
        let name = p.file_name().unwrap().to_string_lossy();
        ensure!(
            name == format!("events-{n:05}.jsonl") || name == format!("events-{n:05}.jsonl.zst"),
            "missing journal part"
        );
    }
    Ok(files)
}

pub fn checkpoint(run_id: &str, e: &Engine) -> Value {
    let mut value = serde_json::json!({"type":"account_checkpoint","run_id":run_id,"accounting_version":e.model_version,"sequence":e.last_sequence,"universe":e.universe,"accounts":e.accounts});
    if e.model_version >= 4 {
        value["paper_epoch"] = serde_json::json!(e.paper_epoch);
        value["predecessor_run_id"] = serde_json::json!(e.predecessor_run_id);
    }
    value
}
fn validate_checkpoint(m: &Manifest, report: &Value, terminal: &Record) -> Result<Vec<Account>> {
    let c = &report["recovery"];
    ensure!(
        report["recording_complete"] == true
            && matches!(terminal.input.event, InputKind::Stop { .. }),
        "unclean checkpoint"
    );
    ensure!(
        c["run_id"] == m.run_id
            && c["accounting_version"] == model_of(m.format)
            && c["sequence"].as_u64() == Some(terminal.input.sequence),
        "checkpoint identity mismatch"
    );
    ensure!(
        c["universe"] == serde_json::to_value(&m.universe)?
            && c["accounts"] == report["accounts"]
            && terminal.events.last() == Some(c),
        "checkpoint account/metadata mismatch"
    );
    if m.format >= 4 {
        ensure!(
            c["paper_epoch"] == serde_json::json!(m.paper_epoch)
                && c["predecessor_run_id"] == serde_json::json!(m.predecessor_run_id)
                && c["paper_epoch"] == report["paper_epoch"]
                && c["predecessor_run_id"] == report["predecessor_run_id"],
            "checkpoint epoch mismatch"
        );
    }
    Ok(serde_json::from_value(c["accounts"].clone())?)
}
fn last_record(path: &Path) -> Result<Record> {
    let mut f = File::open(path)?;
    let mut pos = f.metadata()?.len();
    let mut tail = Vec::new();
    loop {
        let n = pos.min(65536) as usize;
        pos -= n as u64;
        f.seek(SeekFrom::Start(pos))?;
        let mut buf = vec![0; n];
        f.read_exact(&mut buf)?;
        buf.extend(tail);
        tail = buf;
        ensure!(tail.last() == Some(&b'\n'), "incomplete terminal record");
        if let Some(i) = tail[..tail.len() - 1].iter().rposition(|b| *b == b'\n') {
            return Ok(serde_json::from_slice(&tail[i + 1..])?);
        }
        if pos == 0 {
            return Ok(serde_json::from_slice(&tail)?);
        }
        ensure!(
            tail.len() <= 64 * 1024 * 1024,
            "terminal checkpoint exceeds 64 MiB; use explicit recovery"
        );
    }
}
pub fn recover(dir: &Path) -> Result<(Universe, Vec<Account>)> {
    let m: Manifest =
        serde_json::from_reader(BufReader::new(File::open(dir.join("manifest.json"))?))?;
    ensure!(matches!(m.format, 1..=13), "unsupported recovery format");
    if m.format >= 3 && dir.join("final.json").exists() {
        let report: Value =
            serde_json::from_reader(BufReader::new(File::open(dir.join("final.json"))?))?;
        if report["recording_complete"] == true {
            let files = event_files(dir)?;
            let last = last_record(files.last().context("missing checkpoint journal")?)?;
            return Ok((m.universe.clone(), validate_checkpoint(&m, &report, &last)?));
        }
    }
    // Unclean stop: resume from the newest summary, written only after every earlier
    // record was synced. Replaying a weeks-long run takes hours and needs every
    // archived frame; the hub publishes before fsync, so an unclean hub stop loses some.
    // Since model 11 it is also rewritten within 1 s of an order or fill event, so at most
    // ~1 s of account activity is lost (plus <= 60 s of shadow depletion); in-flight
    // attempts are settled (model 10+) or paused (older) in main. Replay stays the
    // fallback for runs that ended before their first summary.
    if let Ok(file) = File::open(dir.join("status.json")) {
        let status: Value = serde_json::from_reader(BufReader::new(file))?;
        eprintln!("{}: unclean stop; paper accounts resume from the last minute summary", dir.display());
        return Ok((m.universe.clone(), serde_json::from_value(status["accounts"].clone())?));
    }
    let prior = replay(dir, None, true)?;
    Ok((prior.universe, prior.accounts))
}
/// Explicit experiment funding only. Same-ID restarts recover rather than refund.
pub fn paper_epoch(
    root: &Path,
    prior: Option<&Path>,
    requested: Option<&str>,
) -> Result<(Option<String>, Option<String>, bool)> {
    let previous: Option<Manifest> = prior
        .map(|p| -> Result<_> {
            Ok(serde_json::from_reader(BufReader::new(File::open(
                p.join("manifest.json"),
            )?))?)
        })
        .transpose()?;
    let Some(id) = requested else {
        return Ok((
            previous.as_ref().and_then(|m| m.paper_epoch.clone()),
            previous.and_then(|m| m.predecessor_run_id),
            false,
        ));
    };
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "invalid paper epoch ID"
    );
    if previous
        .as_ref()
        .is_some_and(|m| m.paper_epoch.as_deref() == Some(id))
    {
        return Ok((Some(id.into()), previous.unwrap().predecessor_run_id, false));
    }
    if root.exists() {
        for entry in fs::read_dir(root)? {
            let path = entry?.path().join("manifest.json");
            if path.is_file() {
                let m: Manifest = serde_json::from_reader(BufReader::new(File::open(path)?))?;
                ensure!(
                    m.paper_epoch.as_deref() != Some(id),
                    "paper epoch ID already used; refusing new funding"
                );
            }
        }
    }
    if let Some(p) = prior {
        let final_report: Value = serde_json::from_reader(BufReader::new(
            File::open(p.join("final.json"))
                .context("new epoch requires a durable predecessor checkpoint")?,
        ))?;
        ensure!(
            previous.as_ref().unwrap().format >= 3 && final_report["recording_complete"] == true,
            "new epoch requires a clean predecessor checkpoint"
        );
        recover(p)?;
    }
    Ok((Some(id.into()), previous.map(|m| m.run_id), true))
}
pub fn latest(root: &Path) -> Result<Option<PathBuf>> {
    if !root.exists() {
        return Ok(None);
    }
    let current = root.join("current.json");
    if current.exists() {
        let id: String = serde_json::from_str(&fs::read_to_string(current)?)?;
        ensure!(
            id.starts_with("run-") && !id.contains(['/', '\\']),
            "invalid current run pointer"
        );
        let dir = root.join(id);
        ensure!(
            dir.join("manifest.json").is_file(),
            "current run manifest missing; refusing older balances"
        );
        return Ok(Some(dir));
    }
    let mut paths = Vec::new();
    for e in fs::read_dir(root)? {
        let e = e?;
        if e.file_type()?.is_dir()
            && e.file_name().to_string_lossy().starts_with("run-")
            && e.path().join("manifest.json").exists()
        {
            paths.push(e.path())
        }
    }
    paths.sort();
    Ok(paths.pop())
}
