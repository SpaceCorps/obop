use super::*;
use obop_storage::blob::{Blobs, Catalog, MemoryBytes, NewBlob, Owner};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// A place that can be down, and that remembers what files were called.
#[derive(Default)]
struct Place {
    mem: MemoryBytes,
    down: AtomicBool,
    names: Mutex<Vec<String>>,
}

impl Place {
    fn up(&self) -> Result<()> {
        if self.down.load(Ordering::SeqCst) {
            Err("the place is down".into())
        } else {
            Ok(())
        }
    }
}

impl BlobBytes for Place {
    fn put(&self, k: &str, b: &[u8]) -> Result<()> {
        self.up()?;
        self.mem.put(k, b)
    }
    fn put_named(&self, k: &str, b: &[u8], n: Named<'_>) -> Result<()> {
        self.names.lock().unwrap().push(n.name.into());
        self.put(k, b)
    }
    fn open(&self, k: &str) -> Result<Option<Box<dyn Read + Send>>> {
        self.up()?;
        self.mem.open(k)
    }
    fn delete(&self, k: &str) -> Result<bool> {
        self.up()?;
        self.mem.delete(k)
    }
    fn keys(&self) -> Result<Vec<String>> {
        self.up()?;
        self.mem.keys()
    }
}

#[derive(Default)]
struct Choice {
    active: Mutex<Option<Arc<Place>>>,
    others: Mutex<Vec<Arc<Place>>>,
}

impl Places for Choice {
    fn active(&self) -> Result<Option<Arc<dyn BlobBytes>>> {
        Ok(self.active.lock().unwrap().clone().map(|p| p as _))
    }
    fn others(&self) -> Result<Vec<Arc<dyn BlobBytes>>> {
        let v = self.others.lock().unwrap();
        Ok(v.iter().map(|p| p.clone() as _).collect())
    }
}

struct World {
    own: Arc<Place>,
    drive: Arc<Place>,
    choice: Arc<Choice>,
    routes: Arc<Routed>,
    files: Catalog,
}

fn world() -> World {
    let (own, drive) = (Arc::new(Place::default()), Arc::new(Place::default()));
    let choice = Arc::new(Choice::default());
    let routes = Arc::new(Routed::new(own.clone()));
    routes.attach(choice.clone());
    let files = Catalog::new(obop_storage::open("memory:").unwrap(), routes.clone());
    World {
        own,
        drive,
        choice,
        routes,
        files,
    }
}

impl World {
    fn upload(&self, text: &str) -> String {
        let new = NewBlob {
            filename: format!("{text}.txt"),
            content_type: "text/plain".into(),
            uploader: "ada".into(),
            ..NewBlob::default()
        };
        let id = self.files.put(text.as_bytes(), new).unwrap().id;
        self.files
            .attach(
                &id,
                &Owner {
                    filename: format!("{text}.txt"),
                    ..Owner::new("doc", text, "file")
                },
            )
            .unwrap();
        id
    }
    fn use_drive(&self) {
        *self.choice.active.lock().unwrap() = Some(self.drive.clone());
    }
    fn text(&self, id: &str) -> Result<Option<Vec<u8>>> {
        self.files.read_all(id, 1000)
    }
    fn move_all(&self, budget: Duration) -> Result<Moved> {
        let about = |k: &str| {
            Ok(self
                .files
                .info(k)?
                .map(|i| (i.filename().to_string(), i.content_type)))
        };
        self.routes.move_some(&about, budget)
    }
}

const LONG: Duration = Duration::from_secs(60);

#[test]
fn a_change_of_place_leaves_every_older_file_readable() {
    let w = world();
    let old = w.upload("old");
    w.use_drive();
    let new = w.upload("new");
    assert_eq!(w.own.mem.keys().unwrap(), std::slice::from_ref(&old));
    assert_eq!(w.drive.mem.keys().unwrap(), std::slice::from_ref(&new));
    assert_eq!(w.text(&old).unwrap().unwrap(), b"old");
    assert_eq!(w.text(&new).unwrap().unwrap(), b"new");
    // And back again: the files in the Drive are still found.
    *w.choice.active.lock().unwrap() = None;
    w.choice.others.lock().unwrap().push(w.drive.clone());
    let third = w.upload("third");
    assert!(w.own.mem.keys().unwrap().contains(&third));
    assert_eq!(w.text(&new).unwrap().unwrap(), b"new");
}

#[test]
fn a_place_that_is_down_fails_the_upload_and_never_reports_a_file_as_missing() {
    let w = world();
    w.use_drive();
    let id = w.upload("there");
    w.drive.down.store(true, Ordering::SeqCst);
    assert!(w.files.put(b"later", NewBlob::default()).is_err());
    assert!(w.own.mem.keys().unwrap().is_empty(), "not put elsewhere");
    assert!(w.text(&id).unwrap_err().contains("down"));
}

#[test]
fn a_file_changed_in_the_place_is_refused() {
    let w = world();
    w.use_drive();
    let id = w.upload("signed for 100");
    w.drive.mem.put(&id, b"signed for 900").unwrap();
    assert!(w.text(&id).unwrap_err().contains("changed"));
}

#[test]
fn moving_brings_files_with_their_names_and_empties_the_old_place() {
    let w = world();
    let ids: Vec<_> = (0..5).map(|i| w.upload(&format!("f{i}"))).collect();
    w.files.put_derived(&ids[0], "w640", b"thumb").unwrap();
    // Bytes nobody knows stay where they are for the clean-up.
    let stray = id_of(b"stray");
    w.own.mem.put(&stray, b"stray").unwrap();
    w.use_drive();
    // No time at all still moves one, so repeated calls always end.
    let first = w.move_all(Duration::ZERO).unwrap();
    assert_eq!(first, Moved { moved: 1, left: 4 });
    assert_eq!(w.move_all(LONG).unwrap(), Moved { moved: 4, left: 0 });
    assert_eq!(w.move_all(LONG).unwrap(), Moved::default());
    let mut own = w.own.mem.keys().unwrap();
    own.sort();
    let mut want = vec![stray, format!("{}.w640", ids[0])];
    want.sort();
    assert_eq!(own, want);
    let mut names = w.drive.names.lock().unwrap().clone();
    names.sort();
    assert_eq!(names, ["f0.txt", "f1.txt", "f2.txt", "f3.txt", "f4.txt"]);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(w.text(id).unwrap().unwrap(), format!("f{i}").as_bytes());
    }
    assert_eq!(w.files.derived(&ids[0], "w640").unwrap().unwrap(), b"thumb");
}

#[test]
fn a_failed_move_removes_nothing() {
    let w = world();
    let id = w.upload("precious");
    w.use_drive();
    w.drive.down.store(true, Ordering::SeqCst);
    assert!(w.move_all(LONG).is_err());
    assert_eq!(w.own.mem.keys().unwrap(), std::slice::from_ref(&id));
    // A damaged original is not moved, and not removed either.
    w.drive.down.store(false, Ordering::SeqCst);
    w.own.mem.put(&id, b"damaged").unwrap();
    assert!(w.move_all(LONG).is_err());
    assert_eq!(w.own.mem.keys().unwrap(), [id]);
}

#[test]
fn deleting_a_record_deletes_its_file_wherever_it_is() {
    let w = world();
    let old = w.upload("old");
    w.use_drive();
    let new = w.upload("new");
    for (id, rec) in [(&old, "old"), (&new, "new")] {
        w.files.detach_record("doc", rec).unwrap();
        assert!(w.text(id).unwrap().is_none());
    }
    assert!(w.own.mem.keys().unwrap().is_empty());
    assert!(w.drive.mem.keys().unwrap().is_empty());
}

#[test]
fn the_clean_up_of_a_copied_database_never_empties_a_shared_place() {
    let w = world();
    w.use_drive();
    let real = w.upload("real");
    // A copy of the database from before that upload, with the same Drive connected.
    let copy = Catalog::new(obop_storage::open("memory:").unwrap(), w.routes.clone());
    copy.gc(0).unwrap();
    assert_eq!(w.text(&real).unwrap().unwrap(), b"real");
}
