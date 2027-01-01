//! What came by the import keeps its place and its names (docs/takeover.md, part 1).

mod world;

use world::*;

#[tokio::test(flavor = "multi_thread")]
async fn it_is_not_renamed_or_moved() {
    let w = world().await;
    w.import().await;
    let library = w.catalog.create_library("Elsewhere", "movie", "keep", 1).unwrap();
    let title = w.find("Made Up Film").unwrap();
    let before = w.on_the_disk();
    assert!(w.importer.rename_plan(title).unwrap().steps.is_empty());
    w.importer.rename_apply(title).unwrap();
    assert!(w.importer.rename_plans_of_library(w.title("Made Up Film").library_id.unwrap()).unwrap().is_empty());
    assert!(w.lifecycle.move_title(title, library.id, w.sam).is_err());
    assert!(w.importer.make_title_folders(w.find("Waiting Film").unwrap(), Some(w.sam)).is_err());
    assert_eq!(w.on_the_disk(), before);

    // Taken over, all three do what they are for.
    w.db.write().execute_batch("DELETE FROM hands_off_title; DELETE FROM hands_off_item").unwrap();
    assert!(!w.importer.rename_plan(title).unwrap().steps.is_empty());
    w.importer.make_title_folders(w.find("Waiting Film").unwrap(), Some(w.sam)).unwrap();
    w.lifecycle.move_title(title, library.id, w.sam).unwrap();
    assert_ne!(w.on_the_disk(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_that_is_removed_leaves_its_files() {
    let w = world().await;
    w.import().await;
    let before = w.on_the_disk();
    let films = w.catalog.libraries().unwrap().into_iter().find(|l| l.folder == "Films").unwrap();
    w.lifecycle.forget_library_titles(films.id, w.sam).unwrap();
    w.catalog.delete_library(films.id).unwrap();
    assert!(w.find("Invented Film").is_none());
    assert_eq!(w.on_the_disk(), before);
    // And the import can bring them in once more.
    w.import().await;
    assert_eq!(w.files().len(), 4);
}
