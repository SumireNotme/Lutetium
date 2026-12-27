//! Append-only beta archive. Each flush closes a gzip member, permitting
//! recovery up to the last complete chunk even after an abrupt shutdown.
use super::*;
use flate2::{Compression, write::GzEncoder};
use std::io::Read;

const MIB: u64 = 1 << 20;
const LIMIT: u64 = 8192 * MIB;
const SEGMENT: u64 = 16 * MIB;
const RESERVE: u64 = 1024 * MIB;
const FILE_LIMIT: usize = 16384;
const CHUNK: usize = 256 * 1024;
const MAX_LINE: u64 = 4096;

pub(super) fn field(dir: &Path) -> PathBuf {
    dir.join("field-020")
}

fn space(dir: &Path) -> io::Result<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}
fn capacity(used: u64, files: usize, free: u64) -> bool {
    // Includes slack for the next segment, temporary summaries and receipts.
    used <= LIMIT - 32 * MIB && files + 5 < FILE_LIMIT && free >= RESERVE + 32 * MIB
}

struct Archive {
    dir: PathBuf,
    session: u128,
    index: u64,
    used: u64,
    files: usize,
    ledger: File,
    file: File,
    raw: u64,
    bytes: u64,
    chunk: Vec<u8>,
    crc: crc32fast::Hasher,
}
fn filename(session: u128, index: u64) -> String {
    format!("trace-{session:016}-{index:06}.jsonl.gz")
}
fn create(dir: &Path, session: u128, index: u64) -> io::Result<File> {
    File::create_new(dir.join(filename(session, index)))
}
impl Archive {
    fn open(dir: &Path, session: u128, tr: &Trace) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let (mut used, mut files) = (0u64, 0);
        for entry in fs::read_dir(dir)? {
            used = used.saturating_add(entry?.metadata()?.len());
            files += 1;
            if files >= FILE_LIMIT {
                break;
            }
        }
        Self::check(dir, used, files, tr)?;
        let mut ledger = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("ledger.jsonl"))?;
        let file = create(dir, session, 0)?;
        // Start on a fresh line even after a torn ledger append.
        writeln!(
            ledger,
            "\n{}",
            serde_json::json!({"session":session.to_string(),"start":env!("CARGO_PKG_VERSION")})
        )?;
        ledger.sync_data()?;
        Ok(Self {
            dir: dir.to_owned(),
            session,
            index: 0,
            used: used + 2 * MIB,
            files: files + 3,
            ledger,
            file,
            raw: 0,
            bytes: 0,
            chunk: Vec::with_capacity(CHUNK + 4096),
            crc: crc32fast::Hasher::new(),
        })
    }
    fn check(dir: &Path, used: u64, files: usize, tr: &Trace) -> io::Result<()> {
        let free = space(dir)?;
        tr.near_limit.store(
            used >= LIMIT * 4 / 5 || files >= FILE_LIMIT * 4 / 5 || free < RESERVE + 512 * MIB,
            Relaxed,
        );
        if !capacity(used, files, free) {
            tr.limit.store(true, Release);
            return Err(io::Error::other("Archive capacity reached"));
        }
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.chunk.is_empty() {
            return Ok(());
        }
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(&self.chunk)?;
        let data = gzip.finish()?;
        self.file.write_all(&data)?;
        self.bytes += data.len() as u64;
        self.chunk.clear();
        Ok(())
    }
    fn seal(&mut self, seq: u64, closed: bool) -> io::Result<()> {
        self.flush()?;
        self.file.sync_data()?;
        let crc = std::mem::replace(&mut self.crc, crc32fast::Hasher::new()).finalize();
        writeln!(
            self.ledger,
            "{}",
            serde_json::json!({"session":self.session.to_string(),"index":self.index,
            "seq":seq,"bytes":self.bytes,"raw":self.raw,"crc32":crc,"closed":closed})
        )?;
        self.ledger.sync_data()
    }
    fn append(&mut self, tr: &Trace, e: &Event) -> io::Result<()> {
        if self.raw >= SEGMENT {
            self.seal(e.seq - 1, false)?;
            self.used += self.bytes + 1024;
            self.files += 1;
            Self::check(&self.dir, self.used, self.files, tr)?;
            self.index += 1;
            self.file = create(&self.dir, self.session, self.index)?;
            self.bytes = 0;
            self.raw = 0;
        }
        let start = self.chunk.len();
        serde_json::to_writer(&mut self.chunk, e)?;
        self.chunk.push(b'\n');
        self.crc.update(&self.chunk[start..]);
        self.raw += (self.chunk.len() - start) as u64;
        if self.chunk.len() >= CHUNK {
            self.flush()?
        }
        Ok(())
    }
}

fn atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(tmp, path)
}
fn report_failed(
    flag: &AtomicBool,
    capture_failed: &mut bool,
    outputs_failed: bool,
    capture_ok: Option<bool>,
) -> bool {
    if let Some(ok) = capture_ok {
        *capture_failed = !ok;
    }
    let failed = outputs_failed || *capture_failed;
    let was_failed = flag.swap(failed, AcqRel);
    failed && !was_failed
}

pub(super) fn write_log(tr: &Trace, rx: Receiver<Event>) -> io::Result<()> {
    let dir = field(&common::data().join("logs"));
    let session = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let mut file = Archive::open(&dir, session, tr)?;
    let mut stats = Analyzer {
        run: format!("{session:016}"),
        ..Default::default()
    };
    let mut writer_lag_ms = 0;
    let (mut seq, mut last_drop) = (0u64, 0u64);
    let mut last = Instant::now();
    let mut synced = Instant::now();
    let mut next_snapshot = 0;
    let mut complete = false;
    let mut capture_failed = false;
    loop {
        let ev = rx.recv_timeout(Duration::from_millis(150)).ok();
        let finished = tr.seal.load(Acquire) && ev.is_none();
        let ev = if finished { rx.try_recv().ok() } else { ev };
        let finished = finished && ev.is_none();
        let drops = tr.drops.load(Relaxed);
        let loss = (drops > last_drop).then(|| Event {
            seq: 0,
            ms: tr.now(),
            kind: "lost".into(),
            s: Sample::default(),
            id: 0,
            value: drops - last_drop,
        });
        last_drop = drops;
        for mut e in loss.into_iter().chain(ev) {
            complete = e.kind == "exit";
            seq += 1;
            e.seq = seq;
            writer_lag_ms = writer_lag_ms.max(tr.now().saturating_sub(e.ms));
            file.append(tr, &e)?;
            stats.feed(e);
        }
        let requested = tr.report.swap(false, SeqCst);
        if last.elapsed().as_secs() >= 2 || finished || requested {
            if finished {
                stats.finish();
                file.seal(seq, complete)?;
            } else {
                file.flush()?;
                if synced.elapsed().as_secs() >= 30 || requested {
                    file.file.sync_data()?;
                    synced = Instant::now();
                }
            }
            let cfg = tr.cfg.lock().unwrap().clone();
            let report = serde_json::json!({"max_writer_lag_ms":writer_lag_ms,"version":env!("CARGO_PKG_VERSION"),"session":session.to_string(),"live":!finished,"complete":finished && complete,"time_ms":tr.now(),"settings":{
                "enabled":cfg.enabled,"delay_ms":cfg.delay_ms,"pause_ctrl":cfg.pause_ctrl,"manual":cfg.manual,"resume_ms":cfg.resume_ms,"full_trace":cfg.full_trace},
                "retention_mib":LIMIT/MIB,"seq":seq,"index":file.index,"analysis":stats,"pending_attempt":stats.attempt.is_some() || stats.job.is_some(),"observer_age_ms":tr.now().saturating_sub(tr.obs_ms.load(Relaxed))});
            let data = serde_json::to_vec_pretty(&report)?;
            // A locked report must not stop raw capture.
            let mut failed = atomic(&dir.join("summary.json"), &data).is_err();
            if finished || tr.now() >= next_snapshot {
                next_snapshot = tr.now() + 30000;
                failed |= atomic(&dir.join(format!("run-{session:016}.json")), &data).is_err();
            }
            let capture_ok = if requested {
                let ok = atomic(&dir.join("capture.json"), &data).is_ok();
                tr.captured.store(ok, Release);
                Some(ok)
            } else {
                None
            };
            if report_failed(&tr.report_error, &mut capture_failed, failed, capture_ok) {
                common::fault::record(common::fault::Fault::Report, None);
            }
            last = Instant::now();
        }
        if finished {
            return Ok(());
        }
    }
}
fn segments(dir: &Path, compressed: bool) -> io::Result<Vec<(u64, u64, PathBuf)>> {
    let mut list = vec![];
    for ent in fs::read_dir(dir)? {
        let path = ent?.path();
        let suffix = if compressed { ".jsonl.gz" } else { ".jsonl" };
        if let Some((a, b)) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|s| s.strip_prefix("trace-"))
            .and_then(|s| s.strip_suffix(suffix))
            .and_then(|s| s.split_once('-'))
            && let (Ok(run), Ok(idx)) = (a.parse::<u64>(), b.parse::<u64>())
        {
            if list.len() >= FILE_LIMIT {
                return Err(io::Error::other("Too many segments"));
            }
            list.push((run, idx, path));
        }
    }
    list.sort();
    Ok(list)
}

fn scan(reader: impl Read, stats: &mut Analyzer) -> io::Result<()> {
    let mut reader = BufReader::new(reader.take(SEGMENT + MAX_LINE + 1));
    let mut line = Vec::with_capacity(320);
    let mut total = 0;
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        total += line.len() as u64;
        if total > SEGMENT + MAX_LINE || !line.ends_with(b"\n") {
            return Err(io::Error::other("Incomplete or oversized record"));
        }
        match serde_json::from_slice::<Event>(&line) {
            Ok(e) => stats.feed(e),
            Err(_) => {
                stats.malformed += 1;
                stats.gap(stats.last_ms);
            }
        }
    }
    if total == 0 {
        return Err(io::Error::other("Empty segment"));
    }
    Ok(())
}
pub(super) struct Findings {
    out: std::io::BufWriter<File>,
    bytes: u64,
    failed: bool,
}
impl Findings {
    pub fn push(&mut self, row: (&str, u64, u64, u64, &str)) -> bool {
        if self.failed || self.bytes >= 8 * MIB {
            return false;
        }
        let mut bytes = serde_json::to_vec(&row).expect("technical tuple");
        bytes.push(b'\n');
        self.bytes += bytes.len() as u64;
        self.failed = self.out.write_all(&bytes).is_err();
        !self.failed
    }
}
pub(crate) fn replay(dir: &Path, field_only: bool) -> io::Result<()> {
    // Old and beta outputs stay separate. Never mix evidence across generations.
    let beta = field(dir);
    if !dir.is_dir() || field_only && !beta.is_dir() {
        return Err(io::Error::other("Missing logs"));
    }
    for (root, compressed) in [(dir, false), (beta.as_path(), true)] {
        if !root.exists() || (field_only && !compressed) {
            continue;
        }
        let list = segments(root, compressed)?;
        if list.is_empty() && !compressed && beta.exists() {
            continue;
        }
        let tmp = root.join("findings.tmp");
        let index = Findings {
            out: std::io::BufWriter::new(File::create(&tmp)?),
            bytes: 0,
            failed: false,
        };
        let mut stats = Analyzer {
            index: Some(index),
            ..Default::default()
        };
        for (session, idx, path) in list {
            let tag = format!("{session:016}");
            if stats.run != tag {
                stats.finish();
                stats.reset_run(tag);
            }
            let result = File::open(path).and_then(|f| {
                if compressed {
                    scan(
                        flate2::read::MultiGzDecoder::new(BufReader::new(f)),
                        &mut stats,
                    )
                } else {
                    scan(f, &mut stats)
                }
            });
            if result.is_err() {
                stats.malformed += 1;
                stats.note(stats.last_ms, "uncertain.unreadable_segment", idx);
                stats.gap(stats.last_ms);
            }
        }
        stats.finish();
        if stats.counts.is_empty() {
            stats.note(0, "uncertain.empty_corpus", 0)
        }
        let mut index = stats.index.take().unwrap();
        index.out.flush()?;
        if index.failed {
            return Err(io::Error::other("Findings write failed"));
        }
        drop(index);
        fs::rename(tmp, root.join("findings.jsonl"))?;
        atomic(
            &root.join("replay.json"),
            &serde_json::to_vec_pretty(&stats)?,
        )?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Uses independent writer and delayed producers in an isolated test folder"]
    fn shutdown_receipts() {
        for complete in [true, false] {
            let (tr, rx) = channel(&Settings::default(), 64);
            let t = tr.clone();
            let writer = std::thread::spawn(move || write_log(&t, rx));
            tr.simple("start");
            let late = tr.clone();
            let producer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(45));
                late.simple("observe");
            });
            if complete {
                crate::runtime::shutdown(
                    &tr,
                    [
                        producer,
                        std::thread::spawn(|| {}),
                        std::thread::spawn(|| {}),
                    ],
                );
            } else {
                tr.finish(false);
                producer.join().unwrap();
            }
            writer.join().unwrap().unwrap();
            let dir = field(&common::data().join("logs"));
            let r: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.join("summary.json")).unwrap()).unwrap();
            let ledger = fs::read_to_string(dir.join("ledger.jsonl")).unwrap();
            let last: serde_json::Value =
                serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
            assert_eq!(last["closed"], complete);
            assert_eq!(r["complete"], complete);
            let counts = &r["analysis"]["counts"];
            assert_eq!(counts["exit"] == 1, complete);
            assert_eq!(counts["observe"] == 1, complete);
            assert_eq!(counts["shutdown_incomplete"] == 1, !complete);
        }
    }
    #[test]
    fn report_failure_recovers_and_can_fail_again() {
        let flag = AtomicBool::new(false);
        let mut capture_failed = false;
        assert!(report_failed(
            &flag,
            &mut capture_failed,
            false,
            Some(false)
        ));
        assert!(!report_failed(&flag, &mut capture_failed, false, None));
        assert!(flag.load(Acquire));
        assert!(!report_failed(
            &flag,
            &mut capture_failed,
            false,
            Some(true)
        ));
        assert!(!flag.load(Acquire));
        assert!(report_failed(&flag, &mut capture_failed, true, None));
    }
    #[test]
    #[ignore = "Writes a full-size synthetic archive beside the isolated test runner"]
    fn archive_rollover() {
        let (tr, rx) = channel(&Settings::default(), 128);
        let t = tr.clone();
        let writer = std::thread::spawn(move || write_log(&t, rx));
        tr.simple("schema_020");
        tr.configure(&Settings::default());
        tr.simple("start");
        // Blocking test producer so a queue drop cannot mask a storage failure.
        for n in 0..120000 {
            tr.tx
                .send(Event {
                    seq: 0,
                    ms: tr.now(),
                    kind: "test_load".into(),
                    s: Sample::default(),
                    id: n,
                    value: n * 1234567,
                })
                .unwrap();
        }
        tr.tx
            .send(Event {
                seq: 0,
                ms: tr.now(),
                kind: "exit".into(),
                s: Sample::default(),
                id: 0,
                value: 0,
            })
            .unwrap();
        tr.seal.store(true, Release);
        writer.join().unwrap().unwrap();
        let dir = field(&common::data().join("logs"));
        let r: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("summary.json")).unwrap()).unwrap();
        assert_eq!(r["index"], 1);
        assert_eq!(r["analysis"]["counts"]["test_load"], 120000);
        assert_eq!(r["analysis"]["lost"], 0);
        let session = r["session"].as_str().unwrap().parse().unwrap();
        let mut stats = Analyzer::default();
        for index in 0..=1 {
            let path = dir.join(filename(session, index));
            scan(
                flate2::read::MultiGzDecoder::new(BufReader::new(File::open(&path).unwrap())),
                &mut stats,
            )
            .unwrap();
            assert!(create(&dir, session, index).is_err());
        }
        assert_eq!(stats.counts["test_load"], 120000);
        assert_eq!(stats.last_seq, 120005);
        assert!(stats.groups.is_empty());
    }
    #[test]
    fn no_recycling_near_capacity() {
        assert!(!capacity(LIMIT - 1, 0, u64::MAX));
        assert!(!capacity(1, FILE_LIMIT, u64::MAX));
        assert!(!capacity(1, 0, RESERVE));
        assert!(capacity(1, 1, 2 * RESERVE));
    }
    #[test]
    fn members_recover_prefix_and_reject_corruption() {
        let mut gz = vec![];
        for seq in 1..=2 {
            let mut w = GzEncoder::new(&mut gz, Compression::fast());
            serde_json::to_writer(
                &mut w,
                &Event {
                    seq,
                    ms: seq,
                    kind: "pulse".into(),
                    s: Sample::default(),
                    id: 0,
                    value: 0,
                },
            )
            .unwrap();
            w.write_all(b"\n").unwrap();
            w.finish().unwrap();
        }
        let mut a = Analyzer::default();
        scan(flate2::read::MultiGzDecoder::new(&gz[..]), &mut a).unwrap();
        assert_eq!(a.counts["pulse"], 2);
        gz.pop();
        let mut a = Analyzer::default();
        assert!(scan(flate2::read::MultiGzDecoder::new(&gz[..]), &mut a).is_err());
        assert!(a.counts["pulse"] >= 1);
        assert!(scan(&b"{}"[..], &mut a).is_err())
    }
}
