//! Reading Discord's list from a file: URL, as the tests' fixtures give it.

mod common;

use pulsar_presence::fetch;

#[test]
fn a_file_url_is_read_and_a_missing_one_is_said() {
    let f = common::Fixture::new("fileurl");
    std::fs::write(f.dir.join("a.json"), "[1]").unwrap();
    let d = f.dir.display();
    assert_eq!(fetch(&format!("file://{d}/a.json")).unwrap(), b"[1]");
    assert_eq!(
        fetch(&format!("file://{d}/missing.json")).unwrap_err(),
        format!("{d}/missing.json: No such file or directory (os error 2)")
    );
}
