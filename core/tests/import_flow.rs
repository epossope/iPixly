//! End-to-end import flow over synthetic data: what one file goes through
//! from discovery to a verified archive entry, and what a reimport of the
//! same file must not do (ТЗ §9, критерии приёмки: «повторный импорт без
//! дублей точного содержимого», «ни одного "готово" для неполного файла»).

use ifoto_core::catalog::{Catalog, ResourceKind};
use ifoto_core::jobs::JobManager;
use ifoto_core::store::Store;

fn setup() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path()).unwrap();
    (dir, store)
}

/// A phone reported a Live Photo; the import ran; every part is verified and
/// recorded once.
#[test]
fn a_live_photo_is_imported_once_and_reimported_without_duplicates() {
    let (dir, store) = setup();
    let catalog = Catalog::open(&dir.path().join(".ifoto/catalog.db")).unwrap();
    let jobs = JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();

    let device = catalog.device("apple_usb", "UDID-77", Some("Тестовый iPhone")).unwrap();
    let asset = catalog
        .upsert_asset(device, "UUID-LP", "live_photo", Some("2026-12-22T12:00:00Z"), Some(180), true, false, false)
        .unwrap();

    let img_id = jobs
        .enqueue("apple_usb", "UDID-77", "UUID-LP", "original", "2026/12/lp.heic", Some(11), None)
        .unwrap();
    let vid_id = jobs
        .enqueue("apple_usb", "UDID-77", "UUID-LP", "live_video", "2026/12/lp.mov", Some(13), None)
        .unwrap();
    assert_ne!(img_id, vid_id);

    // Copy both halves, as a worker would.
    for (job, bytes, rel, kind) in [
        (img_id, &b"photo bytes"[..], "2026/12/lp.heic", ResourceKind::Original),
        (vid_id, &b"video bytes!!"[..], "2026/12/lp.mov", ResourceKind::LiveVideo),
    ] {
        let claimed = jobs.claim().unwrap().expect("a job to run");
        assert_eq!(claimed.id, job);
        let stored = store.publish(bytes, rel, claimed.expected_size).expect("bytes verified");
        catalog
            .record_resource(asset, kind, &stored.rel_path, stored.size, &stored.sha256)
            .unwrap();
        jobs.done(job, "apple_usb", stored.size, &stored.sha256).unwrap();
    }

    // A Live Photo keeps both of its resources (ТЗ §9: «не терять отдельный
    // ресурс Live Photo»).
    let resources = catalog.resources_of_asset(asset).unwrap();
    assert_eq!(resources.len(), 2);
    assert_eq!(resources[0].kind, "original");
    assert_eq!(resources[1].kind, "live_video");

    // The queue is empty and nothing is unfinished.
    assert!(jobs.claim().unwrap().is_none());
    assert_eq!(jobs.unfinished().unwrap().len(), 0);
    assert_eq!(catalog.all_resources().unwrap().len(), 2);

    // A reimport of the same file from the same phone is a no-op:
    // one asset, one resource, done states kept.
    let again = jobs
        .enqueue("apple_usb", "UDID-77", "UUID-LP", "original", "2026/12/lp.heic", Some(11), None)
        .unwrap();
    assert_eq!(again, img_id, "the same bytes are the same job");
    assert_eq!(jobs.state_of(img_id).unwrap(), "done");
    assert!(jobs.claim().unwrap().is_none());
    // The reimport added nothing: still the two resources of one Live Photo.
    assert_eq!(catalog.all_resources().unwrap().len(), 2);
}

/// An interrupted copy never becomes `done`, and the queue resumes from the
/// first unconfirmed file, not from the beginning.
#[test]
fn an_interrupted_copy_is_an_error_and_the_queue_resumes() {
    let (dir, store) = setup();
    let jobs = JobManager::open(&dir.path().join(".ifoto/jobs.db")).unwrap();

    let first = jobs
        .enqueue("apple_usb", "UDID-1", "UUID-A", "original", "a.heic", Some(50), None)
        .unwrap();
    let second = jobs
        .enqueue("apple_usb", "UDID-1", "UUID-B", "original", "b.heic", None, None)
        .unwrap();

    // The cable is pulled mid-copy: the source delivers fewer bytes than
    // promised. The file stays out of the archive.
    let claimed = jobs.claim().unwrap().unwrap();
    assert_eq!(claimed.id, first);
    assert!(
        store.publish(&b"short"[..], &claimed.rel_path, claimed.expected_size).is_err(),
        "a short source must not publish"
    );
    jobs.fail(first, true, "cable unplugged").unwrap();
    assert!(!store.root().join("a.heic").exists());

    // Resume: the first unconfirmed file runs again, before the rest.
    let resumed = jobs.claim().unwrap().unwrap();
    assert_eq!(resumed.id, first, "the queue resumes from the first unconfirmed file");
    let stored = store.publish(&b"short"[..], &resumed.rel_path, None).unwrap();
    jobs.done(first, "apple_usb", stored.size, &stored.sha256).unwrap();
    let next = jobs.claim().unwrap().unwrap();
    assert_eq!(next.id, second);
}
