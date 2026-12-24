use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Same limit as the kernel, so a symlink loop can't hang us.
const MAX_SYMLINKS: usize = 40;

/// Waits for saves of the config file.
///
/// It watches the directory, not the file: many editors save by putting a new
/// file in place of the old one, and a watch on the file stays with the old
/// one. If the config is a symlink, the directory of its target is watched too.
pub struct ConfigWatcher {
    notify: Inotify,
    path: PathBuf,
    watched: Vec<(WatchDescriptor, PathBuf)>,
}

impl ConfigWatcher {
    pub fn new(path: &Path) -> io::Result<Self> {
        let mut watcher = ConfigWatcher {
            notify: Inotify::init()?,
            path: path.to_path_buf(),
            watched: Vec::new(),
        };
        watcher.watch()?;

        Ok(watcher)
    }

    /// Blocks until the config has been saved. The same watches are kept
    /// between calls, so a save made while the last one is handled is not lost.
    pub fn wait_for_save(&mut self) -> io::Result<()> {
        let mut buffer = [0; 4096];

        loop {
            let mut saved = false;
            for event in self.notify.read_events_blocking(&mut buffer)? {
                saved |= event.mask.contains(EventMask::Q_OVERFLOW)
                    || self.watched.iter().any(|(wd, path)| {
                        *wd == event.wd
                            && path.file_name() == event.name
                            // A new regular file is still empty, it is ready
                            // once closed. A new symlink is ready at once.
                            && (!event.mask.contains(EventMask::CREATE) || path.is_symlink())
                    });
            }

            if saved {
                // The symlinks may lead somewhere else now. This has to come
                // before the config is read, to not miss a save in between.
                self.watch()?;
                return Ok(());
            }
        }
    }

    fn watch(&mut self) -> io::Result<()> {
        let mask = WatchMask::CLOSE_WRITE | WatchMask::MOVED_TO | WatchMask::CREATE;
        let mut watched = Vec::new();

        for path in follow_symlinks(&self.path) {
            match self.notify.watches().add(parent_dir(&path), mask) {
                Ok(wd) => watched.push((wd, path)),
                // A broken symlink can be repaired later, so only the
                // directory of the config itself is required.
                Err(error) if watched.is_empty() => return Err(error),
                Err(_) => break,
            }
        }
        self.watched = watched;

        Ok(())
    }
}

/// The path itself, then each path its symlinks lead to.
fn follow_symlinks(path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![path.to_path_buf()];

    while paths.len() <= MAX_SYMLINKS {
        let last = &paths[paths.len() - 1];
        match fs::read_link(last) {
            Ok(target) => paths.push(parent_dir(last).join(target)),
            Err(_) => break,
        }
    }

    paths
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::os::unix::fs::symlink;
    use std::sync::mpsc::{channel, Receiver};
    use std::thread;
    use std::time::Duration;

    /// A fresh directory, removed at the end of the test.
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "{}-{name}-{}",
                env!("CARGO_PKG_NAME"),
                std::process::id()
            ));
            _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TestDir(dir)
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Sends the content of the config after each save.
    fn saves(path: &Path) -> Receiver<String> {
        let mut watcher = ConfigWatcher::new(path).unwrap();
        let path = path.to_path_buf();
        let (sender, receiver) = channel();
        thread::spawn(move || {
            while watcher.wait_for_save().is_ok() {
                let content = fs::read_to_string(&path).unwrap_or("unreadable".to_string());
                if sender.send(content).is_err() {
                    break;
                }
            }
        });
        receiver
    }

    fn next(saves: &Receiver<String>) -> Option<String> {
        saves.recv_timeout(Duration::from_secs(5)).ok()
    }

    fn assert_no_save(saves: &Receiver<String>) {
        assert_eq!(saves.recv_timeout(Duration::from_millis(300)).ok(), None);
    }

    #[test]
    fn test_save_in_place_is_seen_once_complete() {
        let dir = TestDir::new("in-place");
        let config = dir.path("config.toml");
        fs::write(&config, "a").unwrap();
        let saves = saves(&config);

        let mut file = File::create(&config).unwrap();
        assert_no_save(&saves);
        file.write_all(b"b").unwrap();
        drop(file);
        assert_eq!(next(&saves), Some("b".to_string()));

        fs::write(&config, "c").unwrap();
        assert_eq!(next(&saves), Some("c".to_string()));
    }

    #[test]
    fn test_save_by_replacing_the_file_is_seen() {
        let dir = TestDir::new("replace");
        let config = dir.path("config.toml");
        fs::write(&config, "a").unwrap();
        let saves = saves(&config);

        // Write a new file, then move it over the config.
        for content in ["b", "c"] {
            fs::write(dir.path("new"), content).unwrap();
            fs::rename(dir.path("new"), &config).unwrap();
            assert_eq!(next(&saves), Some(content.to_string()));
        }

        // Move the config to a backup, then write a new one.
        for content in ["d", "e"] {
            fs::rename(&config, dir.path("config.toml~")).unwrap();
            let mut file = File::create(&config).unwrap();
            assert_no_save(&saves);
            file.write_all(content.as_bytes()).unwrap();
            drop(file);
            assert_eq!(next(&saves), Some(content.to_string()));
        }
    }

    #[test]
    fn test_removal_and_other_files_are_ignored() {
        let dir = TestDir::new("ignored");
        let config = dir.path("config.toml");
        fs::write(&config, "a").unwrap();
        let saves = saves(&config);

        fs::write(dir.path("other.toml"), "b").unwrap();
        fs::remove_file(&config).unwrap();
        assert_no_save(&saves);

        fs::write(&config, "c").unwrap();
        assert_eq!(next(&saves), Some("c".to_string()));
    }

    #[test]
    fn test_symlinked_config() {
        let dir = TestDir::new("symlink");
        let config = dir.path("config.toml");
        for name in ["one", "two"] {
            fs::create_dir(dir.path(name)).unwrap();
            fs::write(dir.path(name).join("config.toml"), name).unwrap();
        }
        // config.toml -> link -> one/config.toml
        symlink("one/config.toml", dir.path("link")).unwrap();
        symlink("link", &config).unwrap();
        let saves = saves(&config);

        fs::write(dir.path("one/config.toml"), "b").unwrap();
        assert_eq!(next(&saves), Some("b".to_string()));

        // Lead the link in the middle somewhere else.
        symlink("two/config.toml", dir.path("new")).unwrap();
        fs::rename(dir.path("new"), dir.path("link")).unwrap();
        assert_eq!(next(&saves), Some("two".to_string()));

        fs::write(dir.path("two/config.toml"), "c").unwrap();
        assert_eq!(next(&saves), Some("c".to_string()));

        // Remove the config's own link, then make a new one.
        fs::remove_file(&config).unwrap();
        symlink("one/config.toml", &config).unwrap();
        assert_eq!(next(&saves), Some("b".to_string()));
    }
}
