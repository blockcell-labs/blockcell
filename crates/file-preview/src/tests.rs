use super::*;
use std::io::Write;

#[test]
fn archive_boundaries() {
    for path in [
        "../escape",
        "/etc/passwd",
        "C:/absolute",
        "dir/../file",
        "a\\b",
        "a\0b",
    ] {
        assert!(archive::safe_name(path).is_err());
    }
    assert_eq!(
        archive::safe_name("./docs/中文.txt").unwrap(),
        "docs/中文.txt"
    );
}

#[test]
fn browse_and_extract_without_overwriting() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("files.zip");
    let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
    zip.start_file("folder/data.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"example").unwrap();
    zip.finish().unwrap();
    let request = |action: &str| {
        serde_json::from_value::<Request>(
            serde_json::json!({"path":"files.zip","action":action,"entry":"folder/data.txt"}),
        )
        .unwrap()
    };
    let Output::Bytes(bytes) = preview(root.path(), request("read")).unwrap() else {
        panic!()
    };
    assert_eq!(bytes, b"example");
    assert!(!root.path().join("folder").exists());
    for _ in 0..2 {
        let Output::Json(result) = preview(root.path(), request("extract")).unwrap() else {
            panic!()
        };
        assert_eq!(
            std::fs::read(
                root.path()
                    .join(result["directory"].as_str().unwrap())
                    .join("folder/data.txt")
            )
            .unwrap(),
            b"example"
        );
    }
}

#[test]
fn reads_are_scoped_and_bounded() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("sample"), b"abcdef").unwrap();
    for (name, valid) in [("sample", true), ("../sample", false), ("/", false)] {
        let request = serde_json::from_value(
            serde_json::json!({"path":name,"action":"read","offset":2,"length":3}),
        )
        .unwrap();
        let result = preview(root.path(), request);
        assert_eq!(result.is_ok(), valid);
        if let Ok(Output::Bytes(bytes)) = result {
            assert_eq!(bytes, b"cde");
        }
    }
}
