//! What runs behind the fence can write only in the folder opened for it.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;

use plexar_leap::fence;

fn behind(dir: &Path, line: &str) -> bool {
    (Command::new(env!("CARGO_BIN_EXE_leap")).args([fence::FLAG, "cmd.exe", "/c", line]))
        .current_dir(dir)
        .status()
        .unwrap()
        .success()
}

#[test]
fn only_the_open_folder_can_be_written() {
    let root = std::env::temp_dir().join(format!("leap-fence-{}", std::process::id()));
    let (inside, outside) = (root.join("inside"), root.join("outside"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("old.txt"), "mine").unwrap();
    fence::open(&inside).unwrap();
    assert!(behind(&inside, "echo x> a.txt & mkdir sub & echo x> sub\\b.txt"));
    assert!(inside.join("sub/b.txt").is_file());
    // Also not from a program that a program started.
    behind(&inside, "cmd /c echo x> ..\\outside\\new.txt");
    behind(&inside, "echo x> ..\\outside\\old.txt");
    behind(&inside, "del ..\\outside\\old.txt");
    behind(&inside, "icacls ..\\outside /setintegritylevel (OI)(CI)L");
    behind(&inside, "echo x> ..\\outside\\new.txt");
    assert!(!outside.join("new.txt").exists());
    assert_eq!(std::fs::read_to_string(outside.join("old.txt")).unwrap(), "mine");
    assert!(behind(&inside, "type ..\\outside\\old.txt > read.txt"));
    std::fs::remove_dir_all(&root).unwrap();
}
