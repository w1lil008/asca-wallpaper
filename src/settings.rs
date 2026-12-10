use std::{env, fs, io, path::PathBuf};

const DEFAULT_ANIMATION: &str = "spectral-bloom-120fps.asca";

#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    pub animation: String,
    pub fps: u16,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            animation: DEFAULT_ANIMATION.into(),
            fps: 60,
        }
    }
}

impl Selection {
    pub fn read() -> io::Result<Self> {
        let contents = match fs::read_to_string(config_file()?) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        if let Some((fps, animation)) = contents.trim_end_matches('\n').split_once(' ')
            && let Ok(fps @ (30 | 60 | 90)) = fps.parse()
            && is_animation(animation)
        {
            return Ok(Self {
                animation: animation.into(),
                fps,
            });
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid wallpaper settings",
        ))
    }

    #[cfg(feature = "settings-ui")]
    pub fn save(&self) -> io::Result<()> {
        use std::io::Write;

        let path = config_file()?;
        fs::create_dir_all(path.parent().expect("settings directory"))?;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        let result = writeln!(file, "{} {}", self.fps, self.animation)
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&temporary, path));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

pub fn is_animation(name: &str) -> bool {
    !name.starts_with('.')
        && !name.contains(['/', '\n', '\r', '\0'])
        && name.rsplit_once('.').is_some_and(|(stem, extension)| {
            !stem.is_empty() && extension.eq_ignore_ascii_case("asca")
        })
}

pub fn library() -> io::Result<PathBuf> {
    xdg_directory("XDG_DATA_HOME", ".local/share")
}

pub fn cache() -> io::Result<PathBuf> {
    xdg_directory("XDG_CACHE_HOME", ".cache")
}

fn config_file() -> io::Result<PathBuf> {
    Ok(xdg_directory("XDG_CONFIG_HOME", ".config")?.join("selection"))
}

fn xdg_directory(variable: &str, fallback: &str) -> io::Result<PathBuf> {
    let root = env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let root = root
        .or_else(|| env::home_dir().map(|home| home.join(fallback)))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory unavailable"))?;
    Ok(root.join("asca-wallpaper"))
}
