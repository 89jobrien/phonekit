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
#[allow(unused_imports)] // used by the ignored live test below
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

#[test]
#[ignore = "TODO(solid/di): RsyncPhotoSync has no constructor yet — it reads mac host/key/dest from ~/.phonekit.toml via read_config(); live conformance needs RsyncPhotoSync::new(host, key, dest) pointed at a temp dir (see phonekit-infra lib.rs DI TODO)"]
fn rsync_photo_sync_satisfies_contract_against_localhost() {
    // TODO(testing/conformance): with constructor injection, point
    // dest at a localhost sshd temp dir (or a fake `rsync` on PATH
    // recording argv/stdin) and assert:
    // - only the listed files arrive, relative to root
    // - missing source file -> PhonekitError::Sync
    // - empty list -> Ok, rsync not spawned
    todo!("needs RsyncPhotoSync::new(...) constructor injection first")
}
