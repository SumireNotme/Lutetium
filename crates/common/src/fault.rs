//! Best-effort side channel before an engine exists or when a writer fails.
//! Never pass an error message, filename, argument, path or application ID.
use std::{
    fs,
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(serde::Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Launch,
    EarlyExit,
    StartupTimeout,
    EngineInit,
    Archive,
    Capacity,
    Report,
}
pub fn record(fault: Fault, code: Option<i32>) {
    let _ = append(&super::data().join("logs/field-020"), fault, code);
}
fn append(dir: &std::path::Path, fault: Fault, code: Option<i32>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut out = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("faults.jsonl"))?;
    if out.metadata()?.len() >= 65536 {
        return Ok(());
    }
    let mut data = serde_json::to_vec(&serde_json::json!({
        "utc_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
        "kind":fault,"code":code,"version":env!("CARGO_PKG_VERSION")
    }))?;
    data.push(b'\n');
    out.write_all(&data)?;
    out.sync_data()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_technical_counts() {
        let dir = super::super::home().join(format!("fault-test-{}", std::process::id()));
        append(&dir, Fault::Launch, Some(2)).unwrap();
        let p = dir.join("faults.jsonl");
        let row: serde_json::Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        assert_eq!(row["kind"], "launch");
        assert_eq!(row["code"], 2);
        assert_eq!(row.as_object().unwrap().len(), 4);
        fs::write(&p, [0; 65536]).unwrap();
        append(&dir, Fault::Capacity, None).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().len(), 65536);
        fs::remove_file(p).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
