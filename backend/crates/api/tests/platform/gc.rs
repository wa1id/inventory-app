//! File garbage collection, and its race with uploads of the same content.

use std::time::{Duration, SystemTime};

use http::{Method, StatusCode};
use thuis_kernel::acting;
use thuis_kernel::files::gc::{self, Sweep};
use thuis_kernel::files::{self, ContentHash, FileRecord, NewFile, store};
use thuis_testkit::TestApp;
use thuis_testkit::areas::platform::samples;

#[tokio::test]
async fn gc_keeps_what_is_referenced_for_30_days_and_removes_the_rest() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;
    let store = app.file_store();
    let db = app.db.database();

    let kept: FileRecord = app
        .upload(
            &token,
            alice.personal_space,
            Some("kept.pdf"),
            &samples::pdf("kept"),
        )
        .await
        .json();
    let deleted: FileRecord = app
        .upload(
            &token,
            alice.personal_space,
            Some("old.pdf"),
            &samples::pdf("old"),
        )
        .await
        .json();
    let response = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", deleted.id),
            &token,
            1,
            None,
        )
        .await;
    assert_eq!(response.status, StatusCode::NO_CONTENT);

    // An orphan blob (its row was never committed) and two temp files.
    let orphan = ContentHash::of(b"orphan");
    let orphan_path = store.blob_path(&orphan);
    std::fs::create_dir_all(orphan_path.parent().unwrap()).unwrap();
    std::fs::write(&orphan_path, b"orphan").unwrap();
    let stale = app.files_dir().join("tmp").join("crashed.part");
    std::fs::write(&stale, b"half").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
        .unwrap();
    let fresh = app.files_dir().join("tmp").join("uploading.part");
    std::fs::write(&fresh, b"in progress").unwrap();

    // Deleted today: still referenced.
    let report = gc::run_once(db, &store).await.unwrap();
    assert_eq!(report.blobs, 3);
    assert_eq!(report.removed_blobs, 1, "{report:?}");
    assert_eq!(report.purged_rows, 0);
    assert_eq!(report.removed_temp_files, 1);
    assert!(!orphan_path.exists());
    assert!(!stale.exists());
    assert!(fresh.exists());
    assert_eq!(app.blob_count(), 2);

    // Deleted 31 days ago: the row goes, then the blob.
    app.db.age_file_deletion(deleted.id, 31).await;
    let report = gc::run_once(db, &store).await.unwrap();
    assert_eq!(report.purged_rows, 1, "{report:?}");
    assert_eq!(report.removed_blobs, 1);
    assert_eq!(app.blob_count(), 1);
    assert!(
        store
            .blob_path(&ContentHash::from_hex(&kept.sha256).unwrap())
            .exists()
    );
    let download = app
        .get_as(&format!("/api/v1/files/{}/content", kept.id), &token)
        .await;
    assert_eq!(download.status, StatusCode::OK);
}

#[tokio::test]
async fn gc_skips_content_an_upload_is_storing_right_now() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let store = app.file_store();
    let db = app.db.database();
    let pdf = samples::pdf("racing");
    let hash = ContentHash::of(&pdf);

    // An upload in the middle of its transaction: blob placed, row not
    // committed (GC's snapshot cannot see it), lock held.
    let staged = store.stage_bytes(&pdf).await.unwrap();
    let mut upload = app.db.scoped(alice.id, false).begin().await.unwrap();
    files::create(
        &mut upload,
        &store,
        staged,
        NewFile {
            space_id: alice.personal_space,
            name: Some("racing.pdf"),
            owner: None,
        },
    )
    .await
    .unwrap();
    assert!(store.blob_path(&hash).exists());

    assert_eq!(
        gc::sweep_blob(db, &store, &hash).await.unwrap(),
        Sweep::Busy
    );
    let report = gc::run_once(db, &store).await.unwrap();
    assert_eq!((report.busy, report.removed_blobs), (1, 0), "{report:?}");
    assert!(store.blob_path(&hash).exists());

    upload.commit().await.unwrap();
    assert_eq!(
        gc::sweep_blob(db, &store, &hash).await.unwrap(),
        Sweep::Referenced
    );
    assert!(store.blob_path(&hash).exists());

    // A rolled-back upload leaves an unreferenced blob: removed.
    let other = samples::pdf("rolled back");
    let staged = store.stage_bytes(&other).await.unwrap();
    let mut upload = app.db.scoped(alice.id, false).begin().await.unwrap();
    files::create(
        &mut upload,
        &store,
        staged,
        NewFile {
            space_id: alice.personal_space,
            name: None,
            owner: None,
        },
    )
    .await
    .unwrap();
    upload.rollback().await.unwrap();
    assert_eq!(
        gc::sweep_blob(db, &store, &ContentHash::of(&other))
            .await
            .unwrap(),
        Sweep::Removed
    );
}

#[tokio::test]
async fn an_upload_waits_for_gc_and_puts_the_blob_back() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;
    let store = app.file_store();
    let pdf = samples::pdf("comes back");
    let hash = ContentHash::of(&pdf);

    // The same content was stored before and is now unreferenced.
    let old: FileRecord = app
        .upload(&token, alice.personal_space, Some("old.pdf"), &pdf)
        .await
        .json();
    app.db.age_file_deletion(old.id, 31).await;
    let mut purge = app
        .db
        .database()
        .scoped(acting::system())
        .begin()
        .await
        .unwrap();
    sqlx::query!("DELETE FROM core.files WHERE id = $1", old.id)
        .execute(&mut *purge)
        .await
        .unwrap();
    purge.commit().await.unwrap();
    assert!(store.blob_path(&hash).exists());

    // GC takes the content's lock and is about to delete the blob...
    let mut gc_tx = app
        .db
        .database()
        .scoped(acting::system())
        .begin()
        .await
        .unwrap();
    assert!(store::try_lock(&mut gc_tx, &hash).await.unwrap());

    // ...while the same content is uploaded again: it must wait.
    let upload = {
        let store = store.clone();
        let db = app.db.scoped(alice.id, false);
        let pdf = pdf.clone();
        let space = alice.personal_space;
        tokio::spawn(async move {
            let staged = store.stage_bytes(&pdf).await.unwrap();
            let mut tx = db.begin().await.unwrap();
            let file = files::create(
                &mut tx,
                &store,
                staged,
                NewFile {
                    space_id: space,
                    name: Some("again.pdf"),
                    owner: None,
                },
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            file
        })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !upload.is_finished(),
        "the upload did not wait for the lock"
    );

    // GC deletes the blob and commits (releasing the lock).
    std::fs::remove_file(store.blob_path(&hash)).unwrap();
    gc_tx.commit().await.unwrap();

    // The upload finds no blob and moves its own copy into place.
    let file = tokio::time::timeout(Duration::from_secs(10), upload)
        .await
        .expect("the upload finished")
        .unwrap();
    assert_eq!(std::fs::read(store.blob_path(&hash)).unwrap(), pdf);
    let download = app
        .get_as(&format!("/api/v1/files/{}/content", file.id), &token)
        .await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body.as_ref(), pdf.as_slice());

    // And the next GC run keeps it.
    let report = gc::run_once(app.db.database(), &store).await.unwrap();
    assert_eq!(report.removed_blobs, 0, "{report:?}");
}
