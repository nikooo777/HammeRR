use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub enum Target {
    File,
    Folder,
    NewFile,
}

pub struct Picker {
    pub title: &'static str,
    pub target: Target,
    pub filter: Option<(&'static str, &'static str)>,
}

fn start_folder(current: &str) -> Option<PathBuf> {
    let current = Path::new(current.trim());
    if current.as_os_str().is_empty() {
        return None;
    }
    current
        .ancestors()
        .find(|folder| folder.is_dir())
        .map(Path::to_owned)
}

impl Picker {
    pub fn open(self, current: &str, accept: impl FnOnce(PathBuf) + 'static) {
        let mut dialog = rfd::AsyncFileDialog::new().set_title(self.title);
        if let Some((name, extension)) = self.filter {
            dialog = dialog.add_filter(name, &[extension]);
        }
        if let Some(folder) = start_folder(current) {
            dialog = dialog.set_directory(folder);
        }
        slint::spawn_local(async move {
            let picked = match self.target {
                Target::File => dialog.pick_file().await,
                Target::Folder => dialog.pick_folder().await,
                Target::NewFile => dialog.save_file().await,
            };
            if let Some(file) = picked {
                accept(file.path().to_owned());
            }
        })
        .expect("event loop is running");
    }
}
