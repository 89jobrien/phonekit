//! Conformance suite for the `PhotoSync` port (testing
//! dimension 5). One suite per trait, run against every impl.
//!
//! Contract under test (from phonekit-domain `PhotoSync`):
//! - sync(root, files) transfers exactly `files`, resolved
//!   relative to `root` — never files outside the given list
//! - files that do not exist are an Err (PhonekitError::Sync),
//!   not a silent skip of the whole batch marker
//! - empty file list is Ok and transfers nothing
//! - failures are PhonekitError::Sync, never panics

use phonekit_domain::{PhonekitError, PhotoSync};
use phonekit_infra::RsyncPhotoSync;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

struct FakeSync {
    calls: RefCell<Vec<(PathBuf, Vec<PathBuf>)>>,
}

impl PhotoSync for FakeSync {
    fn sync(&self, root: &Path, files: &[PathBuf]) -> Result<(), PhonekitError> {
        self.calls
            .borrow_mut()
            .push((root.to_path_buf(), files.to_vec()));
        Ok(())
    }
}

fn assert_photo_sync_contract<S: PhotoSync>(sync: &S, root: &Path) {
    let files = vec![root.join("a.jpg"), root.join("sub/b.jpg")];
    sync.sync(root, &files)
        .expect("contract: syncing existing files succeeds");
    sync.sync(root, &[]).expect("contract: empty batch is Ok");
}

#[test]
fn fake_photo_sync_satisfies_contract() {
    let fake = FakeSync {
        calls: RefCell::new(Vec::new()),
    };
    assert_photo_sync_contract(&fake, Path::new("/dcim"));
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 2, "contract: both calls recorded");
    assert_eq!(
        calls[0].1.len(),
        2,
        "contract: batch passed through verbatim"
    );
    assert!(calls[1].1.is_empty(), "contract: empty batch stays empty");
}

#[cfg(unix)]
#[test]
fn rsync_photo_sync_satisfies_contract_against_fake_rsync() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("phonekit-conformance-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    let root = dir.join("dcim");
    std::fs::create_dir_all(&bin).expect("create fake bin dir");
    std::fs::create_dir_all(root.join("sub")).expect("create dcim tree");
    std::fs::write(root.join("a.jpg"), b"a").expect("write a.jpg");
    std::fs::write(root.join("sub/b.jpg"), b"b").expect("write sub/b.jpg");

    let args_file = dir.join("rsync-args.txt");
    let stdin_file = dir.join("rsync-stdin.txt");
    let fake = bin.join("rsync");
    let write_fake = |exit_code: u8| {
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\ncat > '{}'\nexit {exit_code}\n",
                args_file.display(),
                stdin_file.display()
            ),
        )
        .expect("write fake rsync");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake rsync");
    };
    write_fake(0);

    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let mut new_path = std::ffi::OsString::from(bin.as_os_str());
    new_path.push(":");
    new_path.push(&old_path);
    // SAFETY: nextest runs each test in its own process, and no other
    // test in this binary spawns a process or reads PATH concurrently,
    // so mutating PATH here cannot race.
    unsafe {
        std::env::set_var("PATH", new_path);
    }

    let sync = RsyncPhotoSync::new(
        "user@localhost".to_string(),
        "/tmp/unused-key".to_string(),
        "/tmp/phonekit-dest".to_string(),
    );
    let files = vec![root.join("a.jpg"), root.join("sub/b.jpg")];
    sync.sync(&root, &files).expect("fake rsync exits 0");

    let args = std::fs::read_to_string(&args_file).expect("fake rsync recorded argv");
    let stdin = std::fs::read_to_string(&stdin_file).expect("fake rsync recorded stdin");
    assert!(
        args.lines()
            .any(|l| l == "user@localhost:/tmp/phonekit-dest"),
        "contract: destination is host:path in argv, got {args}"
    );
    assert!(
        args.lines().any(|l| l == format!("{}/", root.display())),
        "contract: source root with trailing slash in argv, got {args}"
    );
    assert_eq!(
        stdin, "a.jpg\nsub/b.jpg\n",
        "contract: exactly the listed files, relative to root"
    );

    // Transfer failure: non-zero rsync exit maps to PhonekitError::Sync.
    write_fake(23);
    let err = sync
        .sync(&root, &files)
        .expect_err("contract: non-zero rsync is an error");
    assert!(
        matches!(err, PhonekitError::Sync(_)),
        "contract: failures are PhonekitError::Sync, got {err:?}"
    );

    // Empty batch: Ok, and rsync is never spawned.
    let _ = std::fs::remove_file(&args_file);
    sync.sync(&root, &[]).expect("contract: empty batch is Ok");
    assert!(
        !args_file.exists(),
        "contract: empty batch must not spawn rsync"
    );

    // SAFETY: see the set_var above; the fake-rsync PATH is restored
    // before this process exits.
    unsafe {
        std::env::set_var("PATH", old_path);
    }
}
