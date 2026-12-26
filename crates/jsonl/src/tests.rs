use super::*;
use serde_json::{json, Value};

#[test]
fn stale_handles_do_not_mix_file_generations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("version.jsonl");
    let mut file = JsonlFile::open(&path)?;
    file.append_batch(&[1, 2, 3])?;
    std::fs::write(&path, "333\n4\n")?;
    assert!(file.read::<u64>(0).is_err());
    file.rebuild_index()?;
    assert_eq!(file.read::<u64>(0)?, 333);
    Ok(())
}

#[test]
fn million_record_index_is_bounded() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("million.jsonl");
    std::fs::write(&path, b"42\n".repeat(1_000_000))?;
    let mut file = JsonlFile::open(&path)?;
    assert_eq!(file.len(), 1_000_000);
    assert_eq!(file.read::<u64>(999_999)?, 42);
    assert!(path.with_extension("idx").metadata()?.len() < 8_010_000);
    Ok(())
}

#[test]
fn sparse_file_crosses_four_gibibytes() -> io::Result<()> {
    let mut file = tempfile::tempfile()?;
    let begin = 5_u64 * 1024 * 1024 * 1024;
    file.seek(SeekFrom::Start(begin))?;
    file.write_all(b"42\n")?;
    let mut positions = Vec::new();
    scan(&mut file, begin..begin + 3, |offset, line| {
        positions.push((offset, line.to_vec()));
        Ok(())
    })?;
    assert_eq!(positions, vec![(begin, b"42\n".to_vec())]);
    Ok(())
}

#[test]
fn concurrent_writers_and_damaged_offset_recovery() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("shared.jsonl");
    std::thread::scope(|scope| {
        for number in 0..6 {
            let path = &path;
            scope.spawn(move || {
                JsonlFile::open(path)
                    .unwrap()
                    .append_batch(&[number; 100])
                    .unwrap()
            });
        }
    });
    let mut file = JsonlFile::open(&path)?;
    assert_eq!(file.len(), 600);
    file.verify_index()?;
    let mut index = OpenOptions::new()
        .write(true)
        .open(path.with_extension("idx"))?;
    index.seek(SeekFrom::Start(512))?;
    index.write_all(&[255; 8])?;
    assert!(file.verify_index().is_err());
    let rows = file.read_range::<u64>(0..600)?;
    for number in 0..6 {
        assert_eq!(rows.iter().filter(|row| **row == number).count(), 100);
    }
    file.verify_index()
}

#[test]
fn utf8_ranges_tail_replacement_and_recovery() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("data.jsonl");
    std::fs::write(&path, "\"中文🦀\"\r\n\n1\n2")?;
    let mut file = JsonlFile::open(&path)?;
    assert_eq!(file.len(), 3);
    assert_eq!(file.read::<Value>(0)?, json!("中文🦀"));
    assert_eq!(file.tail::<u32>(2)?, vec![1, 2]);
    assert!(file.read_range::<Value>(1..4).is_err());
    file.append_batch(&[3, 4])?;
    assert_eq!(file.read_range::<u32>(1..5)?, vec![1, 2, 3, 4]);
    std::fs::write(path.with_extension("idx"), b"broken")?;
    assert_eq!(JsonlFile::open(&path)?.len(), 5);
    std::fs::write(&path, "3\n4\n")?;
    assert_eq!(JsonlFile::open(&path)?.read::<u32>(0)?, 3);
    std::fs::write(&path, "4\n3\n")?;
    assert_eq!(JsonlFile::open(&path)?.read::<u32>(0)?, 4);
    Ok(())
}

#[test]
fn damaged_tail_never_overwritten() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("data.jsonl");
    std::fs::write(&path, "1\n{\"x\":")?;
    let mut file = JsonlFile::open(&path)?;
    assert_eq!(file.len(), 1);
    assert!(file.append(&2).is_err());
    assert_eq!(std::fs::read_to_string(path)?, "1\n{\"x\":");
    Ok(())
}

#[test]
fn offsets_cross_pages_and_byte_budget() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pages.jsonl");
    let mut file = JsonlFile::open(&path)?;
    file.append_batch(&(0..5000).collect::<Vec<_>>())?;
    file.append(&5000)?;
    assert_eq!(file.read::<u64>(4096)?, 4096);
    assert_eq!(file.page::<u64>(Some(5000), 30, 10)?.rows, vec![4998, 4999]);
    assert_eq!(file.tail::<u64>(2)?, vec![4999, 5000]);
    assert_eq!(
        reverse_lines(&mut File::open(path)?, 2, 1024)?,
        b"4999\n5000\n"
    );
    Ok(())
}
