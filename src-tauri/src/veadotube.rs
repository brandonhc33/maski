//! Instancias abiertas de veadotube (mini o completo).
//!
//! Cada instancia escribe `~/.veadotube/instances/<id>`: un JSON con `time`
//! (timestamp Unix que renueva mientras sigue abierta), `name`, `id`,
//! `version`, `language` y `server` si tiene la API activa. El id es
//! `<tipo>-<arranque en 16 hex>-<PID en 8 hex>`. Se ignoran el JSON inválido
//! y los archivos con `time` de hace más de 10 s.
use serde::Deserialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const STALE_AFTER: Duration = Duration::from_secs(10);
/// Un archivo de instancia ocupa unos cientos de bytes; más es sospechoso.
const MAX_INSTANCE_FILE: u64 = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Instance {
    pub id: String,
    pub name: String,
    pub pid: u32,
    /// Marca de arranque del id; sólo sirve para ordenar instancias.
    pub launch: u64,
    pub server: Option<String>,
}

#[derive(Deserialize)]
struct InstanceFile {
    time: f64,
    #[serde(default)]
    name: String,
    id: String,
    #[serde(default)]
    server: Option<String>,
}

/// `$HOME/.veadotube/instances`; veadotube usa `HOME` igual que Maski.
pub(crate) fn instances_directory() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".veadotube/instances"))
}

/// Instancias vivas del directorio, en cualquier orden.
pub(crate) fn live_instances(directory: &Path, now: SystemTime) -> Vec<Instance> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| read_instance(&entry.path(), now))
        .collect()
}

/// La instancia que arrancó más tarde.
pub(crate) fn newest(instances: &[Instance]) -> Option<&Instance> {
    instances.iter().max_by_key(|instance| instance.launch)
}

fn read_instance(path: &Path, now: SystemTime) -> Option<Instance> {
    let file_name = path.file_name()?.to_str()?;
    let mut contents = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_INSTANCE_FILE)
        .read_to_string(&mut contents)
        .ok()?;
    let file: InstanceFile = serde_json::from_str(&contents).ok()?;
    // El nombre del archivo es el id: uno distinto no es de veadotube.
    if file.id != file_name || !is_fresh(file.time, now) {
        return None;
    }
    let (launch, pid) = parse_id(&file.id)?;
    Some(Instance {
        id: file.id,
        name: file.name,
        pid,
        launch,
        server: file.server.filter(|server| !server.is_empty()),
    })
}

fn is_fresh(time: f64, now: SystemTime) -> bool {
    let Ok(now) = now.duration_since(UNIX_EPOCH) else {
        return false;
    };
    // La documentación sólo dice «timestamp Unix»: se aceptan segundos y,
    // por si acaso, milisegundos.
    let seconds = if time > 1e11 { time / 1000.0 } else { time };
    seconds.is_finite() && (now.as_secs_f64() - seconds).abs() <= STALE_AFTER.as_secs_f64()
}

/// `(arranque, PID)` de un id `<tipo>-<16 hex>-<8 hex>`.
fn parse_id(id: &str) -> Option<(u64, u32)> {
    let mut parts = id.split('-');
    let kind = parts.next()?;
    let launch = parts.next()?;
    let pid = parts.next()?;
    if parts.next().is_some()
        || kind.is_empty()
        || launch.len() != 16
        || pid.len() != 8
        || !kind
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return None;
    }
    Some((
        u64::from_str_radix(launch, 16).ok()?,
        u32::from_str_radix(pid, 16).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
    struct TempDirectory(PathBuf);
    impl TempDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "maski-veadotube-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, contents: &str) {
            fs::write(self.0.join(name), contents).unwrap();
        }
    }
    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(id: &str, time: f64) -> String {
        format!(
            r#"{{"time":{time},"name":"veadotube mini","id":"{id}","version":"2.2","language":"en","server":"127.0.0.1:38163"}}"#
        )
    }

    #[test]
    fn parses_the_documented_id() {
        assert_eq!(
            parse_id("mini-08df2a59a90d02b7-000b1abc"),
            Some((0x08df_2a59_a90d_02b7, 0x000b_1abc))
        );
        assert_eq!(
            parse_id("veado-08dd3cd72f015bb9-000681a2").unwrap().1,
            0x681a2
        );
        assert_eq!(parse_id("mini-08df2a59a90d02b7"), None);
        assert_eq!(parse_id("mini-08df2a59a90d02b7-000b1abc-1"), None);
        assert_eq!(parse_id("mini-zzzzzzzzzzzzzzzz-000b1abc"), None);
        assert_eq!(parse_id("../x-08df2a59a90d02b7-000b1abc"), None);
    }

    #[test]
    fn keeps_only_fresh_valid_instances_and_picks_the_newest_launch() {
        let directory = TempDirectory::new();
        let now = UNIX_EPOCH + Duration::from_secs(1_791_000_000);
        let seconds = 1_791_000_000.0;
        directory.write(
            "mini-08df2a59a90d02b7-000b1abc",
            &file("mini-08df2a59a90d02b7-000b1abc", seconds - 2.5),
        );
        directory.write(
            "mini-08df2a59a90d0300-00000064",
            &file("mini-08df2a59a90d0300-00000064", (seconds - 1.0) * 1000.0),
        );
        // Abandonada hace 11 s, JSON inválido y nombre que no es su id.
        directory.write(
            "mini-08df2a59a90d0400-000000c8",
            &file("mini-08df2a59a90d0400-000000c8", seconds - 11.0),
        );
        directory.write("mini-08df2a59a90d0500-0000012c", "{\"time\":");
        directory.write("otra", &file("mini-08df2a59a90d0600-00000190", seconds));
        let mut instances = live_instances(&directory.0, now);
        instances.sort_by_key(|instance| instance.pid);
        assert_eq!(
            instances
                .iter()
                .map(|instance| instance.pid)
                .collect::<Vec<_>>(),
            [100, 0x000b_1abc]
        );
        assert_eq!(instances[0].server.as_deref(), Some("127.0.0.1:38163"));
        assert_eq!(newest(&instances).unwrap().pid, 100);
        assert!(live_instances(&directory.0.join("no-existe"), now).is_empty());
    }
}
