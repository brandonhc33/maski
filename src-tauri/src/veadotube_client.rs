//! Cliente de la API de veadotube: sigue y cambia los estados del avatar (las
//! expresiones) de la instancia de arranque más reciente, la misma de la que
//! `VeadotubeSource` recibe el video.
//!
//! El hilo `maski-veadotube-api` posee el WebSocket `ws://<server>/?n=Maski`
//! (veadotube rechaza a los clientes sin nombre) y sólo conecta a `127.0.0.1`
//! o `::1` leídos del archivo de instancia. Cada mensaje lleva delante su
//! canal (`nodes:{…}`); el saludo `instance:{…}` y los canales desconocidos se
//! ignoran. Pide la lista de nodos y sigue con `listen` todos los
//! `stateEvents` que haya, sin suponer el id `mini`, para servir también a
//! veadotube completo. No usa la API GET: `thumb` sólo existe por WebSocket y
//! la cabecera `Veadotube-Command` llega invertida en mini 2.2.
//!
//! El socket no bloquea: el hilo espera con `poll` a que lleguen datos, a un
//! comando (un `eventfd` que despierta `set_state`) o a la siguiente búsqueda
//! de instancia, así un `set` sale al momento sin despertar el hilo cada pocos
//! milisegundos.
//!
//! La expresión de un perfil (`prefer_state`) queda pendiente hasta que llega
//! la primera lista de estados de su nodo: entonces se pone si existe en el
//! avatar o se recuerda para avisar de que no está. Un `set` posterior la
//! sustituye.
use crate::{
    types::{Expression, ExpressionGroup, VeadotubeExpressions},
    veadotube,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use nix::{
    poll::{PollFd, PollFlags, PollTimeout, poll},
    sys::eventfd::{EfdFlags, EventFd},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{self, Cursor},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    os::fd::AsFd,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use tungstenite::{HandshakeError, Message, WebSocket, protocol::WebSocketConfig};

const CLIENT_NAME: &str = "Maski";
const LISTEN_TOKEN: &str = "maski";
/// Como la fuente de video: el puerto cambia en cada arranque de veadotube.
const RETARGET_INTERVAL: Duration = Duration::from_millis(250);
/// Entre reintentos contra la misma instancia, para no insistir sobre ella.
const RECONNECT_BACKOFF: Duration = Duration::from_secs(1);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
const HANDSHAKE_POLL: Duration = Duration::from_millis(50);
/// Al arrancar, veadotube escribe su archivo de instancia sin `server` y lo
/// añade 0,5 s después: hasta este plazo se considera que está conectando.
const SERVER_GRACE: Duration = Duration::from_secs(2);
/// veadotube no documenta si `listen` avisa de los cambios de la lista (otro
/// avatar, estados nuevos o miniaturas editadas): se vuelve a pedir.
const REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// Un `peek` de un estado desconocido pide la lista como mucho cada segundo.
const RELIST_INTERVAL: Duration = Duration::from_secs(1);
/// Sin respuesta en este plazo se pasa a la siguiente miniatura.
const THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(2);
/// En V0 el mensaje más grande, una miniatura de 139×126, ocupó 46 KB.
const MAX_MESSAGE: usize = 1024 * 1024;
const MAX_THUMBNAIL_PNG: usize = 512 * 1024;
/// Rondan 128×128 sin serlo siempre (128×129 y 139×126 en V0).
const MAX_THUMBNAIL_SIDE: u32 = 512;
const MAX_THUMBNAIL_CACHE: usize = 16 * 1024 * 1024;
const MAX_NODES: usize = 16;
const MAX_STATES: usize = 256;
/// Ids, nombres y hashes.
const MAX_TEXT: usize = 256;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClientState {
    /// Ninguna instancia de veadotube abierta.
    NotFound,
    /// La instancia más reciente no anuncia un servidor en `127.0.0.1` o `::1`
    /// pasado `SERVER_GRACE`: su servidor WebSocket está desactivado
    /// (`websocket: false` en su configuración) o no es local.
    NoServer,
    Connecting,
    Connected,
    /// Falló la conexión o se cortó; se reintenta cada segundo.
    Disconnected(String),
}

/// PNG decodificable y de lados acotados.
#[derive(PartialEq, Eq)]
pub(crate) struct Thumbnail {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Thumbnail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Thumbnail({}×{}, {} bytes)",
            self.width,
            self.height,
            self.png.len()
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AvatarState {
    /// Lo que espera `set`; en mini 2.2 es igual al nombre.
    pub id: String,
    pub name: String,
    pub thumbnail: Option<Arc<Thumbnail>>,
}

/// Nodo `stateEvents`: en mini, el único con id `mini` («avatar state»).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StateNode {
    pub id: String,
    pub name: String,
    pub states: Vec<AvatarState>,
    /// Cima de la pila de estados (`peek`).
    pub current: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClientSnapshot {
    pub state: ClientState,
    /// Id de la instancia elegida.
    pub instance: Option<String>,
    /// Vacío mientras no hay conexión.
    pub nodes: Vec<StateNode>,
    /// Estado preferido que no estaba en el avatar conectado.
    pub missing: Option<String>,
}

impl Default for ClientSnapshot {
    fn default() -> Self {
        Self {
            state: ClientState::NotFound,
            instance: None,
            nodes: Vec::new(),
            missing: None,
        }
    }
}

/// Lo que muestra la pestaña Cámara; `None` sin cliente (fuente cámara).
pub(crate) fn expressions(snapshot: Option<&ClientSnapshot>) -> VeadotubeExpressions {
    let Some(snapshot) = snapshot else {
        return VeadotubeExpressions {
            connected: false,
            message: String::new(),
            groups: Vec::new(),
        };
    };
    let groups: Vec<ExpressionGroup> = snapshot
        .nodes
        .iter()
        .map(|node| ExpressionGroup {
            id: node.id.clone(),
            name: node.name.clone(),
            current: node.current.clone(),
            expressions: node
                .states
                .iter()
                .map(|state| Expression {
                    id: state.id.clone(),
                    name: state.name.clone(),
                    thumbnail: state.thumbnail.as_ref().map(|thumbnail| {
                        format!("data:image/png;base64,{}", BASE64.encode(&thumbnail.png))
                    }),
                })
                .collect(),
        })
        .collect();
    let message = match &snapshot.state {
        ClientState::NotFound => "Abre veadotube para elegir aquí su expresión.".into(),
        ClientState::NoServer => "veadotube no ofrece su API local: activa su servidor WebSocket en la configuración de veadotube.".into(),
        ClientState::Connecting => "Conectando con veadotube…".into(),
        ClientState::Disconnected(reason) => format!("{reason}. Se reintenta cada segundo."),
        ClientState::Connected if groups.is_empty() => "Cargando las expresiones de veadotube…".into(),
        ClientState::Connected if groups.iter().all(|group| group.expressions.is_empty()) => {
            "El avatar de veadotube no tiene expresiones.".into()
        }
        ClientState::Connected => snapshot.missing.as_ref().map_or_else(String::new, |state| {
            format!("La expresión «{state}» del perfil no está en este avatar de veadotube.")
        }),
    };
    VeadotubeExpressions {
        connected: snapshot.state == ClientState::Connected,
        message,
        groups,
    }
}

enum Command {
    Set {
        node: String,
        state: String,
    },
    /// `(nodo, estado)` del perfil; `None` olvida el pendiente.
    Prefer(Option<(String, String)>),
    Quit,
}

/// Expresión del perfil a la espera de la lista de su nodo.
#[derive(Default)]
struct Preference {
    pending: Option<(String, String)>,
    /// Se avisa hasta otra elección o hasta perder la conexión.
    missing: Option<String>,
}

impl Preference {
    /// Una elección nueva (del perfil o de Maski) sustituye a la anterior.
    fn replace(&mut self, pending: Option<(String, String)>) {
        self.pending = pending;
        self.missing = None;
    }
}

pub(crate) struct VeadotubeClient {
    commands: Sender<Command>,
    /// Despierta al hilo tras mandar un comando.
    waker: Arc<EventFd>,
    snapshot: Arc<Mutex<ClientSnapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl VeadotubeClient {
    /// `on_change` recibe cada instantánea distinta de la anterior, desde el
    /// hilo del cliente.
    pub(crate) fn start(
        instances_directory: Option<PathBuf>,
        on_change: impl Fn(&ClientSnapshot) + Send + 'static,
    ) -> Result<Self, String> {
        let waker = EventFd::from_flags(EfdFlags::EFD_CLOEXEC | EfdFlags::EFD_NONBLOCK)
            .map(Arc::new)
            .map_err(|error| {
                format!("No se pudo crear el aviso del cliente de veadotube: {error}")
            })?;
        let (commands, commands_rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(ClientSnapshot::default()));
        let publisher = Publisher {
            shared: Arc::clone(&snapshot),
            on_change: Box::new(on_change),
            last: None,
        };
        let thread_waker = Arc::clone(&waker);
        let thread = thread::Builder::new()
            .name("maski-veadotube-api".into())
            .spawn(move || run(instances_directory, &commands_rx, &thread_waker, publisher))
            .map_err(|error| format!("No se pudo crear el hilo de la API de veadotube: {error}"))?;
        Ok(Self {
            commands,
            waker,
            snapshot,
            thread: Some(thread),
        })
    }

    pub(crate) fn snapshot(&self) -> ClientSnapshot {
        self.snapshot
            .lock()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default()
    }

    /// Expresión de un perfil: se pone en cuanto llega la lista de estados de
    /// `node` (al momento si ya está) si existe y no es la actual; si no
    /// existe, la instantánea lo indica. `None` olvida la pendiente.
    pub(crate) fn prefer_state(&self, preferred: Option<(&str, &str)>) -> Result<(), String> {
        self.commands
            .send(Command::Prefer(
                preferred.map(|(node, state)| (node.into(), state.into())),
            ))
            .map_err(|_| "El cliente de veadotube terminó".to_string())?;
        let _ = self.waker.write(1);
        Ok(())
    }

    /// Deja `state` como único estado del nodo. veadotube no responde a
    /// `set`: el cambio llega como `peek` en unos 100 ms.
    pub(crate) fn set_state(&self, node: &str, state: &str) -> Result<(), String> {
        let snapshot = self.snapshot();
        if snapshot.state != ClientState::Connected {
            return Err("veadotube no está conectado".into());
        }
        let exists = snapshot.nodes.iter().any(|candidate| {
            candidate.id == node && candidate.states.iter().any(|known| known.id == state)
        });
        if !exists {
            return Err("La expresión no existe en el avatar de veadotube".into());
        }
        self.commands
            .send(Command::Set {
                node: node.into(),
                state: state.into(),
            })
            .map_err(|_| "El cliente de veadotube terminó".to_string())?;
        let _ = self.waker.write(1);
        Ok(())
    }
}

impl Drop for VeadotubeClient {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        let _ = self.waker.write(1);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Publisher {
    shared: Arc<Mutex<ClientSnapshot>>,
    on_change: Box<dyn Fn(&ClientSnapshot) + Send>,
    /// `None` hasta la primera: también se avisa si es la inicial.
    last: Option<ClientSnapshot>,
}

impl Publisher {
    /// Cada instantánea guardada se avisa después, así el último aviso
    /// siempre es la instantánea actual.
    fn publish(&mut self, snapshot: ClientSnapshot) {
        if self.last.as_ref() == Some(&snapshot) {
            return;
        }
        if let Ok(mut shared) = self.shared.lock() {
            *shared = snapshot.clone();
        }
        (self.on_change)(&snapshot);
        self.last = Some(snapshot);
    }
}

/// Id de la instancia y dirección de su API.
type Target = (String, SocketAddr);

/// La dirección de `server` si es `127.0.0.1` o `::1`: la API no tiene
/// autenticación y un archivo de instancia no debe llevar a Maski a otro
/// equipo. Sin resolver nombres.
fn local_server(server: &str) -> Option<SocketAddr> {
    server.parse::<SocketAddr>().ok().filter(|address| {
        address.port() != 0
            && (address.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST)
                || address.ip() == IpAddr::V6(Ipv6Addr::LOCALHOST))
    })
}

/// La instancia de arranque más reciente (la regla de la fuente de video) y
/// su servidor si es local.
fn find_target(directory: Option<&Path>) -> Option<(String, Option<SocketAddr>)> {
    let instances = directory
        .map(|directory| veadotube::live_instances(directory, SystemTime::now()))
        .unwrap_or_default();
    let instance = veadotube::newest(&instances)?;
    Some((
        instance.id.clone(),
        instance.server.as_deref().and_then(local_server),
    ))
}

fn run(
    directory: Option<PathBuf>,
    commands: &Receiver<Command>,
    waker: &EventFd,
    mut publisher: Publisher,
) {
    let mut thumbnails = Thumbnails::default();
    let mut preference = Preference::default();
    let mut session: Option<Session> = None;
    let mut target = None;
    let mut checked_at: Option<Instant> = None;
    let mut failure: Option<(Target, Instant, String)> = None;
    // Instancia vista sin servidor y desde cuándo.
    let mut without_server: Option<(String, Instant)> = None;
    loop {
        if checked_at.is_none_or(|checked| checked.elapsed() >= RETARGET_INTERVAL) {
            target = find_target(directory.as_deref());
            checked_at = Some(Instant::now());
        }
        let wanted: Option<Target> = target
            .as_ref()
            .and_then(|(id, server)| server.map(|server| (id.clone(), server)));
        // Otra instancia más reciente, otro puerto o ninguna. El aviso de la
        // expresión del perfil es del avatar que se suelta.
        if session
            .as_ref()
            .is_some_and(|active| Some(&active.target) != wanted.as_ref())
        {
            session = None;
            preference.missing = None;
        }
        match (&target, &wanted) {
            (Some((id, _)), None) => {
                if without_server.as_ref().is_none_or(|(seen, _)| seen != id) {
                    without_server = Some((id.clone(), Instant::now()));
                }
            }
            _ => without_server = None,
        }
        let mut state = ClientState::Connected;
        if session.is_none() {
            state = match (&target, &wanted) {
                (None, _) => ClientState::NotFound,
                (Some(_), None) => match &without_server {
                    Some((_, since)) if since.elapsed() < SERVER_GRACE => ClientState::Connecting,
                    _ => ClientState::NoServer,
                },
                (Some(_), Some(wanted)) => {
                    let previous = failure.as_ref().filter(|(failed, _, _)| failed == wanted);
                    match previous {
                        Some((_, at, reason)) if at.elapsed() < RECONNECT_BACKOFF => {
                            ClientState::Disconnected(reason.clone())
                        }
                        _ => {
                            // Los reintentos siguen mostrando el último error.
                            if previous.is_none() {
                                publisher.publish(ClientSnapshot {
                                    state: ClientState::Connecting,
                                    instance: Some(wanted.0.clone()),
                                    nodes: Vec::new(),
                                    missing: None,
                                });
                            }
                            match Session::connect(wanted.clone(), commands, waker, &mut preference)
                            {
                                Ok(new) => {
                                    failure = None;
                                    session = Some(new);
                                    ClientState::Connected
                                }
                                Err(None) => return,
                                Err(Some(reason)) => {
                                    failure =
                                        Some((wanted.clone(), Instant::now(), reason.clone()));
                                    ClientState::Disconnected(reason)
                                }
                            }
                        }
                    }
                }
            };
        }
        match session.as_mut() {
            Some(active) => match active.step(commands, &mut thumbnails, &mut preference) {
                Step::Continue => {}
                Step::Quit => return,
                Step::Lost(reason) => {
                    failure = Some((active.target.clone(), Instant::now(), reason.clone()));
                    state = ClientState::Disconnected(reason);
                    session = None;
                    preference.missing = None;
                }
            },
            // Sin conexión no hay a quién mandar el estado.
            None if quit_requested(commands, &mut preference) => return,
            None => {}
        }
        publisher.publish(ClientSnapshot {
            state,
            instance: session
                .as_ref()
                .map(|active| active.target.0.clone())
                .or_else(|| target.as_ref().map(|(id, _)| id.clone())),
            nodes: session
                .as_ref()
                .map(|active| active.snapshot_nodes(&thumbnails))
                .unwrap_or_default(),
            missing: preference.missing.clone(),
        });
        wait(
            session
                .as_ref()
                .map(|active| (active.socket.get_ref(), active.pending_write)),
            waker,
            checked_at.map_or(Duration::ZERO, |checked| {
                RETARGET_INTERVAL.saturating_sub(checked.elapsed())
            }),
        );
    }
}

/// Vacía los comandos: los `set` se descartan (aunque sustituyen a la
/// expresión del perfil) y la del perfil queda pendiente.
fn quit_requested(commands: &Receiver<Command>, preference: &mut Preference) -> bool {
    loop {
        match commands.try_recv() {
            Ok(Command::Set { .. }) => preference.replace(None),
            Ok(Command::Prefer(pending)) => preference.replace(pending),
            Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return true,
            Err(TryRecvError::Empty) => return false,
        }
    }
}

/// Espera datos del socket (o sitio para lo que quedó por escribir), un
/// comando o el plazo.
fn wait(socket: Option<(&TcpStream, bool)>, waker: &EventFd, timeout: Duration) {
    let mut descriptors = vec![PollFd::new(waker.as_fd(), PollFlags::POLLIN)];
    if let Some((stream, pending_write)) = socket {
        let events = if pending_write {
            PollFlags::POLLIN | PollFlags::POLLOUT
        } else {
            PollFlags::POLLIN
        };
        descriptors.push(PollFd::new(stream.as_fd(), events));
    }
    // Una señal (EINTR) sólo adelanta la vuelta siguiente.
    let _ = poll(
        &mut descriptors,
        PollTimeout::try_from(timeout).unwrap_or(PollTimeout::MAX),
    );
    // Los comandos se leen del canal: basta con vaciar el contador.
    let _ = waker.read();
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StateEntry {
    id: String,
    name: String,
    /// Falta en mini 2.0a y anteriores: sin miniatura.
    thumb_hash: Option<String>,
}

struct Node {
    id: String,
    name: String,
    states: Vec<StateEntry>,
    /// Llegó al menos una lista de estados.
    listed: bool,
    current: Option<String>,
    relisted_at: Option<Instant>,
}

/// Miniatura pedida: se piden de una en una, así un mensaje demasiado grande
/// sólo puede ser de ella.
struct InFlight {
    node: String,
    state: String,
    hash: String,
    sent_at: Instant,
}

/// Caché por `thumbHash`; sobrevive a las reconexiones.
#[derive(Default)]
struct Thumbnails {
    cache: HashMap<String, Arc<Thumbnail>>,
    /// Inválidas, demasiado grandes o de estados inexistentes: no se vuelven
    /// a pedir mientras sigan en la lista.
    rejected: HashSet<String>,
    bytes: usize,
}

impl Thumbnails {
    fn needs(&self, hash: &str) -> bool {
        !self.cache.contains_key(hash) && !self.rejected.contains(hash)
    }

    fn insert(&mut self, hash: String, thumbnail: Thumbnail) -> Result<(), String> {
        if self.bytes + thumbnail.png.len() > MAX_THUMBNAIL_CACHE {
            return Err("la caché de miniaturas está llena".into());
        }
        self.bytes += thumbnail.png.len();
        if let Some(previous) = self.cache.insert(hash, Arc::new(thumbnail)) {
            self.bytes -= previous.png.len();
        }
        Ok(())
    }

    fn reject(&mut self, hash: &str) {
        self.rejected.insert(hash.into());
    }

    /// Olvida las miniaturas que ya no usa ningún estado.
    fn retain(&mut self, referenced: &HashSet<&str>) {
        self.cache
            .retain(|hash, _| referenced.contains(hash.as_str()));
        self.rejected
            .retain(|hash| referenced.contains(hash.as_str()));
        self.bytes = self
            .cache
            .values()
            .map(|thumbnail| thumbnail.png.len())
            .sum();
    }
}

enum Step {
    Continue,
    Quit,
    Lost(String),
}

struct Session {
    target: Target,
    socket: WebSocket<TcpStream>,
    /// Llegó la lista de nodos.
    listed: bool,
    nodes: Vec<Node>,
    /// `(nodo, estado)` cuya miniatura falta.
    queue: VecDeque<(String, String)>,
    in_flight: Option<InFlight>,
    refreshed_at: Instant,
    /// tungstenite guarda lo que el socket no admitió; falta vaciarlo.
    pending_write: bool,
}

impl Session {
    /// `Err(None)` si se pidió salir mientras conectaba.
    fn connect(
        target: Target,
        commands: &Receiver<Command>,
        waker: &EventFd,
        preference: &mut Preference,
    ) -> Result<Self, Option<String>> {
        let address = target.1;
        let stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
            .map_err(|error| Some(format!("No se pudo conectar con veadotube: {error}")))?;
        let configured = stream
            .set_nodelay(true)
            .and_then(|()| stream.set_nonblocking(true));
        configured.map_err(|error| Some(format!("No se pudo preparar el socket: {error}")))?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let started = Instant::now();
        let mut handshake = tungstenite::client::client_with_config(
            format!("ws://{address}/?n={CLIENT_NAME}"),
            stream,
            Some(config),
        );
        // Sin bloquear, la negociación vuelve a mitad de camino hasta que
        // llega la respuesta; entre tanto se atiende la salida.
        let socket = loop {
            match handshake {
                Ok((socket, _)) => break socket,
                Err(HandshakeError::Failure(error)) => {
                    let reason = format!("veadotube rechazó la conexión: {error}");
                    crate::diagnostics::record_error(&reason);
                    return Err(Some(reason));
                }
                Err(HandshakeError::Interrupted(pending)) => {
                    if quit_requested(commands, preference) {
                        return Err(None);
                    }
                    let remaining = HANDSHAKE_TIMEOUT.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        return Err(Some("veadotube no respondió al conectar".into()));
                    }
                    // Tope corto por si quedó parte de la petición por escribir.
                    wait(
                        Some((pending.get_ref().get_ref(), false)),
                        waker,
                        remaining.min(HANDSHAKE_POLL),
                    );
                    handshake = pending.handshake();
                }
            }
        };
        let mut session = Self {
            target,
            socket,
            listed: false,
            nodes: Vec::new(),
            queue: VecDeque::new(),
            in_flight: None,
            refreshed_at: Instant::now(),
            pending_write: false,
        };
        session.send(json!({ "event": "list" })).map_err(Some)?;
        Ok(session)
    }

    fn step(
        &mut self,
        commands: &Receiver<Command>,
        thumbnails: &mut Thumbnails,
        preference: &mut Preference,
    ) -> Step {
        if let Err(reason) = self.flush().and_then(|()| self.read_all(thumbnails)) {
            return Step::Lost(reason);
        }
        loop {
            let result = match commands.try_recv() {
                Ok(Command::Set { node, state }) => {
                    preference.replace(None);
                    self.send_to(&node, json!({ "event": "set", "state": state }))
                }
                Ok(Command::Prefer(pending)) => {
                    preference.replace(pending);
                    Ok(())
                }
                Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return Step::Quit,
                Err(TryRecvError::Empty) => break,
            };
            if let Err(reason) = result {
                return Step::Lost(reason);
            }
        }
        let result = self
            .apply_preference(preference)
            .and_then(|()| self.refresh())
            .and_then(|()| self.request_thumbnail(thumbnails));
        match result {
            Ok(()) => Step::Continue,
            Err(reason) => Step::Lost(reason),
        }
    }

    /// Lee todo lo que haya llegado.
    fn read_all(&mut self, thumbnails: &mut Thumbnails) -> Result<(), String> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    if let Some(incoming) = parse(text.as_str()) {
                        self.handle(incoming, thumbnails)?;
                    }
                }
                Ok(Message::Close(_)) => return Err("veadotube cerró la conexión".into()),
                // Binarios, ping y pong (tungstenite responde a los ping).
                Ok(_) => {}
                Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(());
                }
                Err(tungstenite::Error::Capacity(error)) => {
                    // Si no se descarta, se volvería a pedir al reconectar.
                    let culprit = self.in_flight.take();
                    if let Some(thumbnail) = &culprit {
                        thumbnails.reject(&thumbnail.hash);
                    }
                    let reason = format!(
                        "veadotube envió un mensaje demasiado grande{}: {error}",
                        culprit.map_or(String::new(), |thumbnail| format!(
                            " (miniatura de «{}»)",
                            thumbnail.state
                        ))
                    );
                    crate::diagnostics::record_error(&reason);
                    return Err(reason);
                }
                Err(error) => return Err(format!("Se cortó la conexión con veadotube: {error}")),
            }
        }
    }

    fn handle(&mut self, incoming: Incoming, thumbnails: &mut Thumbnails) -> Result<(), String> {
        match incoming {
            Incoming::Nodes(entries) => {
                self.listed = true;
                let mut previous = std::mem::take(&mut self.nodes);
                for (id, name) in entries {
                    if let Some(index) = previous.iter().position(|node| node.id == id) {
                        let mut node = previous.swap_remove(index);
                        node.name = name;
                        self.nodes.push(node);
                        continue;
                    }
                    // listen responde con list y peek, y después avisa.
                    self.send_to(&id, json!({ "event": "listen", "token": LISTEN_TOKEN }))?;
                    self.nodes.push(Node {
                        id,
                        name,
                        states: Vec::new(),
                        listed: false,
                        current: None,
                        relisted_at: None,
                    });
                }
            }
            Incoming::States { node, states } => {
                let Some(index) = self.nodes.iter().position(|known| known.id == node) else {
                    return Ok(());
                };
                for state in &states {
                    let queued = self.queue.iter().any(|(queued_node, queued_state)| {
                        *queued_node == node && *queued_state == state.id
                    });
                    let requested = self.in_flight.as_ref().is_some_and(|thumbnail| {
                        thumbnail.node == node && thumbnail.state == state.id
                    });
                    if !queued
                        && !requested
                        && state
                            .thumb_hash
                            .as_deref()
                            .is_some_and(|hash| thumbnails.needs(hash))
                    {
                        self.queue.push_back((node.clone(), state.id.clone()));
                    }
                }
                self.nodes[index].states = states;
                self.nodes[index].listed = true;
                let referenced = self
                    .nodes
                    .iter()
                    .flat_map(|known| &known.states)
                    .filter_map(|state| state.thumb_hash.as_deref())
                    .collect();
                thumbnails.retain(&referenced);
            }
            Incoming::Current { node, state } => {
                let Some(known) = self.nodes.iter_mut().find(|known| known.id == node) else {
                    return Ok(());
                };
                // Un estado desconocido indica otro avatar o estados nuevos.
                let unknown = state
                    .as_ref()
                    .is_some_and(|state| !known.states.iter().any(|entry| entry.id == *state));
                known.current = state;
                if unknown
                    && known
                        .relisted_at
                        .is_none_or(|relisted| relisted.elapsed() >= RELIST_INTERVAL)
                {
                    known.relisted_at = Some(Instant::now());
                    self.send_to(&node, json!({ "event": "list" }))?;
                }
            }
            Incoming::Thumbnail { node, state, png } => {
                let Some(requested) = self
                    .in_flight
                    .take_if(|thumbnail| thumbnail.node == node && thumbnail.state == state)
                else {
                    return Ok(());
                };
                // Se guarda con el hash de la lista: si la imagen cambió entre
                // tanto, la lista siguiente trae otro hash y se vuelve a pedir.
                let stored = if png.is_empty() {
                    Err(None)
                } else {
                    decode_thumbnail(&png)
                        .and_then(|thumbnail| thumbnails.insert(requested.hash.clone(), thumbnail))
                        .map_err(Some)
                };
                if let Err(reason) = stored {
                    // Sin reason: el estado ya no existe (`png` vacío).
                    if let Some(reason) = reason {
                        crate::diagnostics::record_error(&format!(
                            "veadotube: miniatura de «{state}» descartada: {reason}"
                        ));
                    }
                    thumbnails.reject(&requested.hash);
                }
            }
        }
        Ok(())
    }

    /// Resuelve la expresión del perfil con la primera lista de su nodo: la
    /// pone si existe y no es la actual, o la recuerda como inexistente.
    fn apply_preference(&mut self, preference: &mut Preference) -> Result<(), String> {
        let Some((node, state)) = &preference.pending else {
            return Ok(());
        };
        if !self.listed {
            return Ok(());
        }
        let known = self.nodes.iter().find(|known| known.id == *node);
        if known.is_some_and(|known| !known.listed) {
            return Ok(());
        }
        let exists = known.is_some_and(|known| known.states.iter().any(|entry| entry.id == *state));
        let current = known.is_some_and(|known| known.current.as_ref() == Some(state));
        let Some((node, state)) = preference.pending.take() else {
            return Ok(());
        };
        if !exists {
            preference.missing = Some(state);
            return Ok(());
        }
        if current {
            return Ok(());
        }
        self.send_to(&node, json!({ "event": "set", "state": state }))
    }

    fn refresh(&mut self) -> Result<(), String> {
        if self.refreshed_at.elapsed() < REFRESH_INTERVAL {
            return Ok(());
        }
        self.refreshed_at = Instant::now();
        self.send(json!({ "event": "list" }))?;
        let nodes: Vec<String> = self.nodes.iter().map(|node| node.id.clone()).collect();
        for node in nodes {
            self.send_to(&node, json!({ "event": "list" }))?;
            self.send_to(&node, json!({ "event": "peek" }))?;
        }
        Ok(())
    }

    fn request_thumbnail(&mut self, thumbnails: &Thumbnails) -> Result<(), String> {
        if self
            .in_flight
            .as_ref()
            .is_some_and(|thumbnail| thumbnail.sent_at.elapsed() < THUMBNAIL_TIMEOUT)
        {
            return Ok(());
        }
        // Sin respuesta: se volverá a encolar con la lista siguiente.
        self.in_flight = None;
        while let Some((node, state)) = self.queue.pop_front() {
            let hash = self
                .nodes
                .iter()
                .find(|known| known.id == node)
                .and_then(|known| known.states.iter().find(|entry| entry.id == state))
                .and_then(|entry| entry.thumb_hash.clone());
            let Some(hash) = hash.filter(|hash| thumbnails.needs(hash)) else {
                continue;
            };
            self.send_to(&node, json!({ "event": "thumb", "state": state }))?;
            self.in_flight = Some(InFlight {
                node,
                state,
                hash,
                sent_at: Instant::now(),
            });
            break;
        }
        Ok(())
    }

    fn send_to(&mut self, node: &str, payload: Value) -> Result<(), String> {
        self.send(json!({
            "event": "payload",
            "type": "stateEvents",
            "id": node,
            "payload": payload,
        }))
    }

    fn send(&mut self, message: Value) -> Result<(), String> {
        match self.socket.send(Message::text(format!("nodes:{message}"))) {
            Ok(()) => Ok(()),
            // El mensaje queda en el búfer y sale con `flush`.
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                self.pending_write = true;
                Ok(())
            }
            Err(error) => Err(format!("No se pudo escribir a veadotube: {error}")),
        }
    }

    fn flush(&mut self) -> Result<(), String> {
        if !self.pending_write {
            return Ok(());
        }
        match self.socket.flush() {
            Ok(()) => {
                self.pending_write = false;
                Ok(())
            }
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                Ok(())
            }
            Err(error) => Err(format!("No se pudo escribir a veadotube: {error}")),
        }
    }

    fn snapshot_nodes(&self, thumbnails: &Thumbnails) -> Vec<StateNode> {
        self.nodes
            .iter()
            .map(|node| StateNode {
                id: node.id.clone(),
                name: node.name.clone(),
                states: node
                    .states
                    .iter()
                    .map(|state| AvatarState {
                        id: state.id.clone(),
                        name: state.name.clone(),
                        thumbnail: state
                            .thumb_hash
                            .as_deref()
                            .and_then(|hash| thumbnails.cache.get(hash))
                            .cloned(),
                    })
                    .collect(),
                current: node.current.clone(),
            })
            .collect()
    }
}

/// Mensaje del canal `nodes` ya validado.
#[derive(Debug, PartialEq, Eq)]
enum Incoming {
    /// `(id, nombre)` de los nodos `stateEvents`.
    Nodes(Vec<(String, String)>),
    States {
        node: String,
        states: Vec<StateEntry>,
    },
    Current {
        node: String,
        state: Option<String>,
    },
    /// `png` en base64; vacío si el estado no existe.
    Thumbnail {
        node: String,
        state: String,
        png: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum NodesMessage {
    List {
        entries: Vec<NodeEntry>,
    },
    Payload {
        #[serde(rename = "type")]
        kind: String,
        id: String,
        payload: Value,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct NodeEntry {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum StatePayload {
    List {
        states: Vec<StateListEntry>,
    },
    Peek {
        #[serde(default)]
        state: Option<String>,
    },
    /// `hash`, `width` y `height` se ignoran: vale el hash de la lista y el
    /// tamaño del PNG.
    Thumb {
        state: String,
        #[serde(default)]
        png: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateListEntry {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    thumb_hash: Option<String>,
}

fn valid_text(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_TEXT
}

/// `None` para otros canales, JSON inválido, nodos que no son `stateEvents`
/// y eventos que Maski no usa.
fn parse(text: &str) -> Option<Incoming> {
    let (channel, body) = text.split_once(':')?;
    // El saludo `instance:{…,"event":"info"}` llega sin pedirlo al conectar.
    if channel != "nodes" {
        return None;
    }
    match serde_json::from_str(body).ok()? {
        NodesMessage::List { entries } => Some(Incoming::Nodes(
            entries
                .into_iter()
                .filter(|entry| entry.kind == "stateEvents" && valid_text(&entry.id))
                .take(MAX_NODES)
                .map(|entry| {
                    let name = if valid_text(&entry.name) {
                        entry.name
                    } else {
                        entry.id.clone()
                    };
                    (entry.id, name)
                })
                .collect(),
        )),
        NodesMessage::Payload { kind, id, payload } if kind == "stateEvents" && valid_text(&id) => {
            match serde_json::from_value(payload).ok()? {
                StatePayload::List { states } => {
                    let mut seen = HashSet::new();
                    Some(Incoming::States {
                        node: id,
                        states: states
                            .into_iter()
                            .filter(|state| valid_text(&state.id) && seen.insert(state.id.clone()))
                            .take(MAX_STATES)
                            .map(|state| StateEntry {
                                name: if valid_text(&state.name) {
                                    state.name
                                } else {
                                    state.id.clone()
                                },
                                id: state.id,
                                thumb_hash: state.thumb_hash.filter(|hash| valid_text(hash)),
                            })
                            .collect(),
                    })
                }
                StatePayload::Peek { state } => Some(Incoming::Current {
                    node: id,
                    state: state.filter(|state| valid_text(state)),
                }),
                StatePayload::Thumb { state, png } if valid_text(&state) => {
                    Some(Incoming::Thumbnail {
                        node: id,
                        state,
                        png,
                    })
                }
                StatePayload::Thumb { .. } | StatePayload::Other => None,
            }
        }
        NodesMessage::Payload { .. } | NodesMessage::Other => None,
    }
}

/// Valida una miniatura en base64: un PNG completo, decodificable y de lados
/// acotados. No supone 128×128.
fn decode_thumbnail(encoded: &str) -> Result<Thumbnail, String> {
    if encoded.len() > MAX_THUMBNAIL_PNG.div_ceil(3) * 4 {
        return Err(format!("supera {} KiB", MAX_THUMBNAIL_PNG / 1024));
    }
    let png = BASE64
        .decode(encoded)
        .map_err(|error| format!("base64 inválido: {error}"))?;
    if !png.starts_with(PNG_SIGNATURE) {
        return Err("no es un PNG".into());
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(&png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_THUMBNAIL_SIDE);
    limits.max_image_height = Some(MAX_THUMBNAIL_SIDE);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| format!("PNG inválido: {error}"))?;
    if image.width() == 0 || image.height() == 0 {
        return Err("PNG vacío".into());
    }
    Ok(Thumbnail {
        width: image.width(),
        height: image.height(),
        png,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::veadotube_source::tests::TempDirectory;
    use std::{
        fs,
        io::Write,
        net::TcpListener,
        sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        time::UNIX_EPOCH,
    };

    /// Mensajes reales de mini 2.2 (V0, `api-websocket.txt`).
    const GREETING: &str = r#"instance:{"name":"veadotube mini","id":"mini-08df2a59a90d02b7-000b1abc","version":"2.2","language":"en","server":"127.0.0.1:38163","event":"info"}"#;
    const NODE_LIST: &str = r#"nodes:{"event":"list","entries":[{"type":"stateEvents","id":"mini","name":"avatar state"},{"type":"boolean","id":"mini","name":"push-to-talk"}]}"#;
    const STATE_LIST: &str = r#"nodes:{"event":"payload","type":"stateEvents","id":"mini","name":"avatar state","payload":{"event":"list","states":[{"id":"aaAAA!","name":"aaAAA!","thumbHash":"19418E3-0-80-81-15-0"},{"id":"aaAAA! 2","name":"aaAAA! 2","thumbHash":"3B2A556-0-8B-7E-0-2"}]}}"#;
    const PEEK: &str = r#"nodes:{"event":"payload","type":"stateEvents","id":"mini","name":"avatar state","payload":{"event":"peek","state":"aaAAA!"}}"#;
    const MISSING_THUMB: &str = r#"nodes:{"event":"payload","type":"stateEvents","id":"mini","name":"avatar state","payload":{"event":"thumb","state":"no-existe","hash":"","width":0,"height":0,"png":""}}"#;

    fn entry(id: &str, hash: &str) -> StateEntry {
        StateEntry {
            id: id.into(),
            name: id.into(),
            thumb_hash: Some(hash.into()),
        }
    }

    fn png(width: u32, height: u32, noise: bool) -> Vec<u8> {
        let mut seed = 0x2545_f491_u32;
        let image = image::RgbaImage::from_fn(width, height, |x, y| {
            if noise {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                image::Rgba(seed.to_le_bytes())
            } else {
                image::Rgba([x as u8, y as u8, 200, 255])
            }
        });
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn accepts_only_local_servers() {
        assert_eq!(
            local_server("127.0.0.1:38163"),
            Some("127.0.0.1:38163".parse().unwrap())
        );
        assert_eq!(
            local_server("[::1]:2424"),
            Some("[::1]:2424".parse().unwrap())
        );
        for server in [
            "192.168.1.20:2424",
            "0.0.0.0:2424",
            "127.0.0.2:2424",
            "[::]:2424",
            "localhost:2424",
            "127.0.0.1:0",
            "127.0.0.1",
            "",
        ] {
            assert_eq!(local_server(server), None, "{server}");
        }
    }

    #[test]
    fn parses_the_messages_of_mini_2_2() {
        assert_eq!(parse(GREETING), None);
        assert_eq!(
            parse(NODE_LIST),
            Some(Incoming::Nodes(vec![(
                "mini".into(),
                "avatar state".into()
            )]))
        );
        assert_eq!(
            parse(STATE_LIST),
            Some(Incoming::States {
                node: "mini".into(),
                states: vec![
                    entry("aaAAA!", "19418E3-0-80-81-15-0"),
                    entry("aaAAA! 2", "3B2A556-0-8B-7E-0-2"),
                ],
            })
        );
        assert_eq!(
            parse(PEEK),
            Some(Incoming::Current {
                node: "mini".into(),
                state: Some("aaAAA!".into()),
            })
        );
        assert_eq!(
            parse(MISSING_THUMB),
            Some(Incoming::Thumbnail {
                node: "mini".into(),
                state: "no-existe".into(),
                png: String::new(),
            })
        );
        // Otro canal, JSON inválido, otro tipo de nodo y eventos sin uso.
        for ignored in [
            r#"otro:{"event":"list"}"#,
            "nodes:{\"event\":\"list\",",
            "nodes",
            r#"nodes:{"event":"payload","type":"boolean","id":"mini","payload":{"event":"get","value":true}}"#,
            r#"nodes:{"event":"payload","type":"stateEvents","id":"mini","payload":{"event":"push","state":"x"}}"#,
            r#"nodes:{"event":"payload","type":"stateEvents","id":"mini","payload":{"event":"list","states":[{"name":"sin id"}]}}"#,
        ] {
            assert_eq!(parse(ignored), None, "{ignored}");
        }
    }

    #[test]
    fn bounds_and_cleans_the_state_list() {
        let long = "x".repeat(MAX_TEXT + 1);
        let mut states = vec![
            json!({ "id": long, "name": "largo" }),
            json!({ "id": "a", "name": "", "thumbHash": "" }),
            json!({ "id": "a", "name": "repetido", "thumbHash": "h" }),
            json!({ "id": "b", "name": "B", "thumbHash": long }),
        ];
        states.extend((0..MAX_STATES).map(|index| json!({ "id": format!("s{index}") })));
        let message = json!({
            "event": "payload",
            "type": "stateEvents",
            "id": "expresiones",
            "payload": { "event": "list", "states": states },
        });
        let Some(Incoming::States { node, states }) = parse(&format!("nodes:{message}")) else {
            panic!("lista no reconocida");
        };
        assert_eq!(node, "expresiones");
        assert_eq!(states.len(), MAX_STATES);
        // Sin nombre se usa el id; sin hash válido, sin miniatura.
        assert_eq!(
            states[..2],
            [
                StateEntry {
                    id: "a".into(),
                    name: "a".into(),
                    thumb_hash: None,
                },
                StateEntry {
                    id: "b".into(),
                    name: "B".into(),
                    thumb_hash: None,
                },
            ]
        );
        let entries: Vec<Value> = (0..MAX_NODES + 4)
            .map(|index| json!({ "type": "stateEvents", "id": format!("n{index}") }))
            .collect();
        let Some(Incoming::Nodes(nodes)) = parse(&format!(
            "nodes:{}",
            json!({ "event": "list", "entries": entries })
        )) else {
            panic!("nodos no reconocidos");
        };
        assert_eq!(nodes.len(), MAX_NODES);
        assert_eq!(nodes[0], ("n0".into(), "n0".into()));
    }

    #[test]
    fn validates_thumbnails_of_any_size_within_bounds() {
        let odd = decode_thumbnail(&BASE64.encode(png(139, 126, false))).unwrap();
        assert_eq!((odd.width, odd.height), (139, 126));
        assert!(odd.png.starts_with(PNG_SIGNATURE));
        let tall = decode_thumbnail(&BASE64.encode(png(128, 129, false))).unwrap();
        assert_eq!((tall.width, tall.height), (128, 129));
        for (encoded, expected) in [
            (BASE64.encode(png(600, 600, false)), "PNG inválido"),
            (BASE64.encode(png(400, 400, true)), "supera"),
            (BASE64.encode(b"GIF89a"), "no es un PNG"),
            (BASE64.encode(b"\x89PNG\r\n\x1a\nbasura"), "PNG inválido"),
            ("%%%".to_string(), "base64"),
        ] {
            let error = decode_thumbnail(&encoded).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[derive(Clone)]
    struct FakeState {
        id: String,
        hash: String,
        /// Vacío: el estado no tiene miniatura (`thumbHash` vacío).
        png: Vec<u8>,
    }

    fn state(id: &str, hash: &str, png: Vec<u8>) -> FakeState {
        FakeState {
            id: id.into(),
            hash: hash.into(),
            png,
        }
    }

    struct FakeAvatar {
        states: Vec<FakeState>,
        current: String,
    }

    struct FakeShared {
        instance: String,
        node: String,
        port: u16,
        avatar: Mutex<FakeAvatar>,
        /// Cambia con cada estado nuevo: los que escuchan reciben `peek`.
        generation: AtomicU64,
        /// Cambiarla corta las conexiones abiertas sin cierre WebSocket.
        epoch: AtomicU64,
        paths: Mutex<Vec<String>>,
        received: Mutex<Vec<String>>,
        connections: AtomicUsize,
        quit: AtomicBool,
    }

    /// Servidor que imita la API de veadotube mini 2.2: cierra a los
    /// clientes sin nombre con un marco de cierre sin negociar, saluda con
    /// `instance`, usa ids iguales a los nombres, `listen` responde `list` y
    /// `peek`, y `set` no responde.
    struct FakeVeadotube {
        shared: Arc<FakeShared>,
        instance_file: PathBuf,
        thread: Option<JoinHandle<()>>,
    }

    impl FakeVeadotube {
        fn start(
            directory: &TempDirectory,
            kind: &str,
            launch: u64,
            node: &str,
            states: Vec<FakeState>,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let instance = format!("{kind}-{launch:016x}-{:08x}", 1000 + launch);
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            let instance_file = directory.0.join(&instance);
            fs::write(
                &instance_file,
                json!({
                    "time": time,
                    "name": "veadotube mini",
                    "id": instance,
                    "version": "2.2",
                    "language": "en",
                    "server": format!("127.0.0.1:{port}"),
                })
                .to_string(),
            )
            .unwrap();
            let current = states[0].id.clone();
            let shared = Arc::new(FakeShared {
                instance,
                node: node.into(),
                port,
                avatar: Mutex::new(FakeAvatar { states, current }),
                generation: AtomicU64::new(0),
                epoch: AtomicU64::new(0),
                paths: Mutex::new(Vec::new()),
                received: Mutex::new(Vec::new()),
                connections: AtomicUsize::new(0),
                quit: AtomicBool::new(false),
            });
            let accepting = Arc::clone(&shared);
            let thread = thread::spawn(move || {
                let mut connections = Vec::new();
                while !accepting.quit.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let serving = Arc::clone(&accepting);
                            connections.push(thread::spawn(move || serve(stream, &serving)));
                        }
                        Err(_) => thread::sleep(Duration::from_millis(5)),
                    }
                }
                for connection in connections {
                    let _ = connection.join();
                }
            });
            Self {
                shared,
                instance_file,
                thread: Some(thread),
            }
        }

        fn instance(&self) -> &str {
            &self.shared.instance
        }

        /// Un cambio hecho desde veadotube.
        fn set_current(&self, state: &str) {
            self.shared.avatar.lock().unwrap().current = state.into();
            self.shared.generation.fetch_add(1, Ordering::AcqRel);
        }

        /// Otro avatar: sólo se avisa con `peek`, como el peor caso.
        fn replace_avatar(&self, states: Vec<FakeState>) {
            let mut avatar = self.shared.avatar.lock().unwrap();
            avatar.current = states[0].id.clone();
            avatar.states = states;
            drop(avatar);
            self.shared.generation.fetch_add(1, Ordering::AcqRel);
        }

        fn drop_connections(&self) {
            self.shared.epoch.fetch_add(1, Ordering::AcqRel);
        }

        fn connections(&self) -> usize {
            self.shared.connections.load(Ordering::Acquire)
        }

        fn paths(&self) -> Vec<String> {
            self.shared.paths.lock().unwrap().clone()
        }

        fn thumb_requests(&self, state: &str) -> usize {
            self.requests("thumb")
                .iter()
                .filter(|requested| *requested == state)
                .count()
        }

        /// Estado de cada petición `event` recibida, en orden.
        fn requests(&self, event: &str) -> Vec<String> {
            self.shared
                .received
                .lock()
                .unwrap()
                .iter()
                .filter_map(|message| {
                    let message: Value =
                        serde_json::from_str(message.strip_prefix("nodes:")?).ok()?;
                    (message["payload"]["event"] == event)
                        .then(|| message["payload"]["state"].as_str().map(String::from))?
                })
                .collect()
        }
    }

    impl Drop for FakeVeadotube {
        fn drop(&mut self) {
            // Como veadotube al cerrarse: corta y borra su archivo.
            self.shared.quit.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let _ = fs::remove_file(&self.instance_file);
        }
    }

    fn serve(stream: TcpStream, shared: &FakeShared) {
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        // La petición se mira sin consumirla: si no tiene nombre, mini
        // responde con un marco de cierre (`88 00`) en lugar de HTTP.
        let mut head = [0; 4096];
        let started = Instant::now();
        let request = loop {
            if shared.quit.load(Ordering::Acquire) || started.elapsed() > Duration::from_secs(2) {
                return;
            }
            match stream.peek(&mut head) {
                Ok(0) => return,
                Ok(read) if head[..read].windows(4).any(|window| window == b"\r\n\r\n") => {
                    break String::from_utf8_lossy(&head[..read]).into_owned();
                }
                Ok(read) if read == head.len() => return,
                Ok(_) => thread::sleep(Duration::from_millis(1)),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return,
            }
        };
        let path = request
            .lines()
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .unwrap_or_default()
            .to_string();
        shared.paths.lock().unwrap().push(path.clone());
        let named = path.split_once('?').is_some_and(|(_, query)| {
            query
                .split('&')
                .any(|pair| pair.strip_prefix("n=").is_some_and(|name| !name.is_empty()))
        });
        if !named {
            let _ = (&stream).write_all(&[0x88, 0x00]);
            return;
        }
        // La petición entera ya está en el socket: no se interrumpe.
        let Ok(mut socket) = tungstenite::accept(stream) else {
            return;
        };
        shared.connections.fetch_add(1, Ordering::AcqRel);
        let epoch = shared.epoch.load(Ordering::Acquire);
        let greeting = json!({
            "name": "veadotube mini",
            "id": shared.instance,
            "version": "2.2",
            "language": "en",
            "server": format!("127.0.0.1:{}", shared.port),
            "event": "info",
        });
        if socket
            .send(Message::text(format!("instance:{greeting}")))
            .is_err()
        {
            return;
        }
        let mut listening = false;
        let mut generation = shared.generation.load(Ordering::Acquire);
        loop {
            if shared.quit.load(Ordering::Acquire) || shared.epoch.load(Ordering::Acquire) != epoch
            {
                return;
            }
            let latest = shared.generation.load(Ordering::Acquire);
            if listening && latest != generation {
                generation = latest;
                let peek = payload(shared, peek_payload(shared));
                if socket.send(peek).is_err() {
                    return;
                }
            }
            match socket.read() {
                Ok(Message::Text(text)) => {
                    shared.received.lock().unwrap().push(text.as_str().into());
                    for reply in respond(shared, text.as_str(), &mut listening) {
                        if socket.send(reply).is_err() {
                            return;
                        }
                    }
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return,
            }
        }
    }

    fn payload(shared: &FakeShared, payload: Value) -> Message {
        let message = json!({
            "event": "payload",
            "type": "stateEvents",
            "id": shared.node,
            "name": "avatar state",
            "payload": payload,
        });
        Message::text(format!("nodes:{message}"))
    }

    fn peek_payload(shared: &FakeShared) -> Value {
        json!({ "event": "peek", "state": shared.avatar.lock().unwrap().current })
    }

    fn respond(shared: &FakeShared, text: &str, listening: &mut bool) -> Vec<Message> {
        let Some(message) = text
            .strip_prefix("nodes:")
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
        else {
            return Vec::new();
        };
        if message["event"] == "list" {
            let entries = json!({
                "event": "list",
                "entries": [
                    { "type": "stateEvents", "id": shared.node, "name": "avatar state" },
                    { "type": "boolean", "id": "mini", "name": "push-to-talk" },
                ],
            });
            return vec![Message::text(format!("nodes:{entries}"))];
        }
        if message["event"] != "payload"
            || message["type"] != "stateEvents"
            || message["id"] != shared.node.as_str()
        {
            return Vec::new();
        }
        let list = || {
            let avatar = shared.avatar.lock().unwrap();
            let states: Vec<Value> = avatar
                .states
                .iter()
                .map(|state| json!({ "id": state.id, "name": state.id, "thumbHash": state.hash }))
                .collect();
            payload(shared, json!({ "event": "list", "states": states }))
        };
        let request = &message["payload"];
        match request["event"].as_str() {
            Some("list") => vec![list()],
            Some("peek") => vec![payload(shared, peek_payload(shared))],
            Some("listen") => {
                *listening = true;
                vec![list(), payload(shared, peek_payload(shared))]
            }
            Some("thumb") => {
                let wanted = request["state"].as_str().unwrap_or_default();
                let avatar = shared.avatar.lock().unwrap();
                let found = avatar.states.iter().find(|state| state.id == wanted);
                let thumb = found.filter(|state| !state.png.is_empty()).map_or_else(
                    || json!({ "event": "thumb", "state": wanted, "hash": "", "width": 0, "height": 0, "png": "" }),
                    // Mini declara 128×128 aunque el PNG mida otra cosa.
                    |state| json!({ "event": "thumb", "state": wanted, "hash": state.hash, "width": 128, "height": 128, "png": BASE64.encode(&state.png) }),
                );
                drop(avatar);
                vec![payload(shared, thumb)]
            }
            Some("set") => {
                let wanted = request["state"].as_str().unwrap_or_default();
                let mut avatar = shared.avatar.lock().unwrap();
                // Un estado inexistente se ignora sin error.
                if avatar.states.iter().any(|state| state.id == wanted) {
                    avatar.current = wanted.into();
                    drop(avatar);
                    shared.generation.fetch_add(1, Ordering::AcqRel);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn wait_for(
        client: &VeadotubeClient,
        what: &str,
        wanted: impl Fn(&ClientSnapshot) -> bool,
    ) -> ClientSnapshot {
        let started = Instant::now();
        loop {
            let snapshot = client.snapshot();
            if wanted(&snapshot) {
                return snapshot;
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{what}: {snapshot:#?}"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn current(snapshot: &ClientSnapshot) -> Option<&str> {
        snapshot.nodes.first()?.current.as_deref()
    }

    fn thumbnail_size(snapshot: &ClientSnapshot, state: &str) -> Option<(u32, u32)> {
        snapshot
            .nodes
            .first()?
            .states
            .iter()
            .find(|known| known.id == state)?
            .thumbnail
            .as_ref()
            .map(|thumbnail| (thumbnail.width, thumbnail.height))
    }

    #[test]
    fn follows_a_fake_mini_and_sets_its_expression() {
        let directory = TempDirectory::new();
        let fake = FakeVeadotube::start(
            &directory,
            "mini",
            1,
            "mini",
            vec![
                state("aaAAA!", "19418E3-0-80-81-15-0", png(128, 129, false)),
                state("aaAAA! 2", "3B2A556-0-8B-7E-0-2", png(139, 126, false)),
                state("roto", "1-0", b"\x89PNG\r\n\x1a\nbasura".to_vec()),
                state("enorme", "2-0", png(600, 600, false)),
                state("sin miniatura", "", Vec::new()),
            ],
        );
        let (changes, changed) = mpsc::channel();
        let client = VeadotubeClient::start(Some(directory.0.clone()), move |snapshot| {
            let _ = changes.send(snapshot.clone());
        })
        .unwrap();
        let snapshot = wait_for(&client, "miniaturas", |snapshot| {
            snapshot.state == ClientState::Connected
                && thumbnail_size(snapshot, "aaAAA! 2").is_some()
                && fake.thumb_requests("enorme") == 1
        });
        assert_eq!(snapshot.instance.as_deref(), Some(fake.instance()));
        let node = &snapshot.nodes[0];
        assert_eq!(
            (node.id.as_str(), node.name.as_str()),
            ("mini", "avatar state")
        );
        assert_eq!(current(&snapshot), Some("aaAAA!"));
        assert_eq!(
            node.states
                .iter()
                .map(|known| known.id.as_str())
                .collect::<Vec<_>>(),
            ["aaAAA!", "aaAAA! 2", "roto", "enorme", "sin miniatura"]
        );
        assert_eq!(thumbnail_size(&snapshot, "aaAAA!"), Some((128, 129)));
        assert_eq!(thumbnail_size(&snapshot, "aaAAA! 2"), Some((139, 126)));
        // Respuesta de «enorme» y otra vuelta: rechazadas, sin repetir.
        thread::sleep(Duration::from_millis(100));
        let snapshot = client.snapshot();
        for rejected in ["roto", "enorme", "sin miniatura"] {
            assert_eq!(thumbnail_size(&snapshot, rejected), None, "{rejected}");
        }
        assert_eq!(fake.thumb_requests("roto"), 1);
        assert_eq!(fake.thumb_requests("sin miniatura"), 0);

        client.set_state("mini", "aaAAA! 2").unwrap();
        wait_for(&client, "set", |snapshot| {
            current(snapshot) == Some("aaAAA! 2")
        });
        fake.set_current("aaAAA!");
        wait_for(&client, "cambio desde veadotube", |snapshot| {
            current(snapshot) == Some("aaAAA!")
        });
        assert!(client.set_state("mini", "no-existe").is_err());
        assert!(client.set_state("otro", "aaAAA!").is_err());

        // Otro avatar: el peek desconocido pide la lista y sólo se piden las
        // miniaturas nuevas.
        fake.replace_avatar(vec![
            state("feliz", "3-0", png(128, 128, false)),
            state("aaAAA!", "19418E3-0-80-81-15-0", png(128, 129, false)),
        ]);
        let snapshot = wait_for(&client, "otro avatar", |snapshot| {
            current(snapshot) == Some("feliz") && thumbnail_size(snapshot, "feliz").is_some()
        });
        assert_eq!(snapshot.nodes[0].states.len(), 2);
        assert_eq!(thumbnail_size(&snapshot, "aaAAA!"), Some((128, 129)));
        assert_eq!(fake.thumb_requests("aaAAA!"), 1);

        assert_eq!(fake.paths(), ["/?n=Maski"]);
        assert_eq!(fake.connections(), 1);
        let published: Vec<_> = changed.try_iter().collect();
        assert!(published.len() > 3);
        assert_eq!(published.last(), Some(&client.snapshot()));
    }

    #[test]
    fn sets_the_profile_expression_once_with_the_first_state_list() {
        let directory = TempDirectory::new();
        let client = VeadotubeClient::start(Some(directory.0.clone()), |_| {}).unwrap();
        // veadotube cerrado: el perfil espera, y uno posterior lo sustituye.
        client.prefer_state(Some(("mini", "aaAAA!"))).unwrap();
        client.prefer_state(Some(("mini", "aaAAA! 2"))).unwrap();
        wait_for(&client, "sin veadotube", |snapshot| {
            snapshot.state == ClientState::NotFound
        });
        let states = || {
            vec![
                state("aaAAA!", "a-0", Vec::new()),
                state("aaAAA! 2", "b-0", Vec::new()),
            ]
        };
        let fake = FakeVeadotube::start(&directory, "mini", 1, "mini", states());
        let snapshot = wait_for(&client, "expresión del perfil", |snapshot| {
            current(snapshot) == Some("aaAAA! 2")
        });
        assert_eq!(expressions(Some(&snapshot)).message, "");
        assert_eq!(fake.requests("set"), ["aaAAA! 2"]);

        // Ya es la actual: no se reenvía.
        client.prefer_state(Some(("mini", "aaAAA! 2"))).unwrap();
        // No está en el avatar, ni en otro nodo: se avisa sin cambiarla.
        for (node, state) in [("mini", "no-existe"), ("ropa", "aaAAA!")] {
            client.prefer_state(Some((node, state))).unwrap();
            let snapshot = wait_for(&client, "aviso", |snapshot| {
                snapshot.missing.as_deref() == Some(state)
            });
            assert_eq!(
                expressions(Some(&snapshot)).message,
                format!("La expresión «{state}» del perfil no está en este avatar de veadotube.")
            );
            assert_eq!(current(&snapshot), Some("aaAAA! 2"));
        }
        // Una elección en Maski quita el aviso.
        client.set_state("mini", "aaAAA!").unwrap();
        let snapshot = wait_for(&client, "elección en Maski", |snapshot| {
            current(snapshot) == Some("aaAAA!")
        });
        assert_eq!(snapshot.missing, None);
        assert_eq!(fake.requests("set"), ["aaAAA! 2", "aaAAA!"]);

        // El aviso es del avatar conectado y el perfil ya se aplicó: con otra
        // instancia (o veadotube reiniciado, que vuelve a su primer estado)
        // ni se avisa ni se repone.
        client.prefer_state(Some(("mini", "no-existe"))).unwrap();
        wait_for(&client, "aviso", |snapshot| snapshot.missing.is_some());
        let restarted = FakeVeadotube::start(&directory, "mini", 2, "mini", states());
        let snapshot = wait_for(&client, "instancia nueva", |snapshot| {
            snapshot.instance.as_deref() == Some(restarted.instance())
                && current(snapshot) == Some("aaAAA!")
        });
        assert_eq!(snapshot.missing, None);
        drop(fake);
        // Sin expresión olvida la pendiente de otro perfil.
        restarted.drop_connections();
        wait_for(&client, "corte", |snapshot| {
            matches!(snapshot.state, ClientState::Disconnected(_))
        });
        client.prefer_state(Some(("mini", "aaAAA! 2"))).unwrap();
        client.prefer_state(None).unwrap();
        wait_for(&client, "reconexión", |snapshot| {
            restarted.connections() == 2 && current(snapshot) == Some("aaAAA!")
        });
        thread::sleep(Duration::from_millis(100));
        assert!(restarted.requests("set").is_empty());
        assert_eq!(client.snapshot().missing, None);
    }

    #[test]
    fn reconnects_to_the_newest_instance_and_after_a_drop() {
        let directory = TempDirectory::new();
        let first = FakeVeadotube::start(
            &directory,
            "mini",
            1,
            "mini",
            vec![state("a", "a-0", png(128, 128, false))],
        );
        let client = VeadotubeClient::start(Some(directory.0.clone()), |_| {}).unwrap();
        wait_for(&client, "primera", |snapshot| {
            snapshot.state == ClientState::Connected && current(snapshot) == Some("a")
        });
        // veadotube completo: otro tipo de instancia y otro id de nodo.
        let second = FakeVeadotube::start(
            &directory,
            "veado",
            2,
            "expresiones",
            vec![state("b", "b-0", png(128, 128, false))],
        );
        let snapshot = wait_for(&client, "más reciente", |snapshot| {
            snapshot.instance.as_deref() == Some(second.instance())
                && current(snapshot) == Some("b")
        });
        assert_eq!(snapshot.nodes[0].id, "expresiones");
        client.set_state("expresiones", "b").unwrap();
        drop(second);
        wait_for(&client, "vuelta a la primera", |snapshot| {
            snapshot.instance.as_deref() == Some(first.instance()) && current(snapshot) == Some("a")
        });
        // Una conexión al principio y otra al volver.
        assert_eq!(first.connections(), 2);
        let started = Instant::now();
        first.drop_connections();
        wait_for(&client, "corte", |snapshot| {
            matches!(snapshot.state, ClientState::Disconnected(_))
        });
        wait_for(&client, "reconexión", |snapshot| {
            first.connections() == 3 && current(snapshot) == Some("a")
        });
        assert!(started.elapsed() >= RECONNECT_BACKOFF);
        drop(first);
        wait_for(&client, "cerrado", |snapshot| {
            snapshot.state == ClientState::NotFound
                && snapshot.instance.is_none()
                && snapshot.nodes.is_empty()
        });
    }

    #[test]
    fn rejects_unnamed_clients_like_mini_and_ignores_remote_servers() {
        let directory = TempDirectory::new();
        let fake = FakeVeadotube::start(
            &directory,
            "mini",
            1,
            "mini",
            vec![state("a", "a-0", Vec::new())],
        );
        // El servidor falso se comporta como mini con un cliente sin nombre.
        let address = format!("ws://127.0.0.1:{}/", fake.shared.port);
        assert!(tungstenite::connect(address).is_err());
        assert_eq!(fake.connections(), 0);
        drop(fake);

        let remote = "mini-0000000000000005-000003ed";
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        fs::write(
            directory.0.join(remote),
            json!({ "time": time, "id": remote, "server": "192.168.1.20:2424" }).to_string(),
        )
        .unwrap();
        let (changes, changed) = mpsc::channel();
        let started = Instant::now();
        let client = VeadotubeClient::start(Some(directory.0.clone()), move |snapshot| {
            let _ = changes.send(snapshot.state.clone());
        })
        .unwrap();
        let snapshot = wait_for(&client, "remoto", |snapshot| {
            snapshot.state == ClientState::NoServer
        });
        // Como al arrancar veadotube: «conectando» hasta agotar la espera.
        assert!(started.elapsed() >= SERVER_GRACE);
        assert_eq!(
            changed.try_iter().collect::<Vec<_>>(),
            [ClientState::Connecting, ClientState::NoServer]
        );
        assert_eq!(snapshot.instance.as_deref(), Some(remote));
        assert!(client.set_state("mini", "a").is_err());
    }

    #[test]
    fn explains_each_state_and_sends_thumbnails_as_data_urls() {
        assert_eq!(expressions(None).message, "");
        let thumbnail = Arc::new(decode_thumbnail(&BASE64.encode(png(128, 129, false))).unwrap());
        let state = |id: &str, thumbnail: Option<Arc<Thumbnail>>| AvatarState {
            id: id.into(),
            name: id.into(),
            thumbnail,
        };
        let node = |states: Vec<AvatarState>| StateNode {
            id: "mini".into(),
            name: "avatar state".into(),
            states,
            current: Some("a".into()),
        };
        let snapshot = |state: ClientState, nodes: Vec<StateNode>| ClientSnapshot {
            state,
            instance: Some("mini-0000000000000001-000003e9".into()),
            nodes,
            missing: None,
        };
        for (client, expected) in [
            (ClientState::NotFound, "Abre veadotube"),
            (ClientState::NoServer, "activa su servidor WebSocket"),
            (ClientState::Connecting, "Conectando con veadotube"),
            (
                ClientState::Disconnected("veadotube cerró la conexión".into()),
                "veadotube cerró la conexión. Se reintenta cada segundo.",
            ),
            (ClientState::Connected, "Cargando las expresiones"),
        ] {
            let shown = expressions(Some(&snapshot(client, Vec::new())));
            assert!(!shown.connected || shown.groups.is_empty());
            assert!(shown.message.contains(expected), "{}", shown.message);
        }
        let empty = expressions(Some(&snapshot(
            ClientState::Connected,
            vec![node(Vec::new())],
        )));
        assert!(empty.connected);
        assert_eq!(
            empty.message,
            "El avatar de veadotube no tiene expresiones."
        );
        let shown = expressions(Some(&snapshot(
            ClientState::Connected,
            vec![node(vec![
                state("a", Some(thumbnail.clone())),
                state("b", None),
            ])],
        )));
        assert_eq!(shown.message, "");
        let group = &shown.groups[0];
        assert_eq!(
            (group.id.as_str(), group.current.as_deref()),
            ("mini", Some("a"))
        );
        assert_eq!(
            group.expressions[0].thumbnail.as_deref(),
            Some(format!("data:image/png;base64,{}", BASE64.encode(&thumbnail.png)).as_str())
        );
        assert_eq!(group.expressions[1].thumbnail, None);
    }

    #[test]
    fn rejects_a_thumbnail_too_large_for_a_message_only_once() {
        let directory = TempDirectory::new();
        // Ruido: el PNG ocupa más que el mensaje máximo.
        let huge = png(700, 700, true);
        assert!(huge.len() * 4 / 3 > MAX_MESSAGE);
        let fake = FakeVeadotube::start(
            &directory,
            "mini",
            1,
            "mini",
            vec![
                state("grande", "g-0", huge),
                state("aaAAA!", "19418E3-0-80-81-15-0", png(128, 129, false)),
            ],
        );
        let client = VeadotubeClient::start(Some(directory.0.clone()), |_| {}).unwrap();
        wait_for(&client, "miniatura tras reconectar", |snapshot| {
            thumbnail_size(snapshot, "aaAAA!").is_some()
        });
        assert_eq!(fake.connections(), 2);
        thread::sleep(RECONNECT_BACKOFF + Duration::from_millis(200));
        let snapshot = client.snapshot();
        assert_eq!(snapshot.state, ClientState::Connected);
        assert_eq!(thumbnail_size(&snapshot, "grande"), None);
        assert_eq!(fake.thumb_requests("grande"), 1);
        assert_eq!(fake.connections(), 2);
    }

    #[test]
    #[ignore = "requiere veadotube abierto (instancia aislada)"]
    fn follows_a_running_veadotube() {
        // MASKI_VEADOTUBE_INSTANCES apunta a la carpeta de una instancia
        // aislada (HOME=/tmp/... veadotube-mini) para no usar la del usuario.
        let directory = std::env::var_os("MASKI_VEADOTUBE_INSTANCES")
            .map(PathBuf::from)
            .or_else(veadotube::instances_directory);
        let started = Instant::now();
        // La hora de cada aviso: sondear la instantánea añadiría su periodo.
        let (changes, changed) = mpsc::channel();
        let client = VeadotubeClient::start(directory.clone(), move |snapshot| {
            let current = current(snapshot).map(String::from);
            let _ = changes.send((Instant::now(), current));
        })
        .unwrap();
        let loaded = |snapshot: &ClientSnapshot| {
            snapshot.state == ClientState::Connected
                && !snapshot.nodes.is_empty()
                && snapshot.nodes.iter().all(|node| {
                    node.current.is_some()
                        && !node.states.is_empty()
                        && node.states.iter().all(|state| state.thumbnail.is_some())
                })
        };
        let snapshot = wait_for(&client, "veadotube", loaded);
        eprintln!(
            "{:?}: estados y miniaturas en {} ms",
            snapshot.instance,
            started.elapsed().as_millis()
        );
        // Lo que recibiría la pestaña Cámara.
        let shown = expressions(Some(&snapshot));
        assert!(shown.connected && shown.message.is_empty());
        assert!(
            shown
                .groups
                .iter()
                .flat_map(|group| &group.expressions)
                .all(|expression| {
                    expression
                        .thumbnail
                        .as_deref()
                        .is_some_and(|url| url.starts_with("data:image/png;base64,"))
                })
        );
        eprintln!(
            "evento de expresiones: {} bytes",
            serde_json::to_string(&shown).unwrap().len()
        );
        for node in &snapshot.nodes {
            eprintln!(
                "nodo {:?} ({:?}), actual {:?}",
                node.id, node.name, node.current
            );
            for state in &node.states {
                let thumbnail = state.thumbnail.as_ref().unwrap();
                eprintln!(
                    "  {:?}: {}×{}, PNG de {} bytes",
                    state.id,
                    thumbnail.width,
                    thumbnail.height,
                    thumbnail.png.len()
                );
            }
        }
        let node = &snapshot.nodes[0];
        let original = node.current.clone().unwrap();
        if let Some(other) = node.states.iter().find(|state| state.id != original) {
            // Como al aplicar un perfil al abrir Maski: un cliente nuevo con
            // la expresión pendiente desde antes de conectar.
            let started = Instant::now();
            let profile = VeadotubeClient::start(directory.clone(), |_| {}).unwrap();
            profile.prefer_state(Some((&node.id, &other.id))).unwrap();
            wait_for(&profile, "expresión del perfil", |snapshot| {
                current(snapshot) == Some(other.id.as_str())
            });
            eprintln!(
                "expresión del perfil puesta {} ms después de arrancar el cliente",
                started.elapsed().as_millis()
            );
            profile
                .prefer_state(Some((&node.id, "maski-no-existe")))
                .unwrap();
            let missing = wait_for(&profile, "expresión inexistente", |snapshot| {
                snapshot.missing.is_some()
            });
            eprintln!("aviso: {}", expressions(Some(&missing)).message);
            assert_eq!(current(&missing), Some(other.id.as_str()));
            drop(profile);
            client.set_state(&node.id, &original).unwrap();
            wait_for(&client, "vuelta a la original", |snapshot| {
                current(snapshot) == Some(original.as_str())
            });
            let mut latencies = Vec::new();
            for target in [&other.id, &original].repeat(3) {
                while changed.try_recv().is_ok() {}
                let sent = Instant::now();
                client.set_state(&node.id, target).unwrap();
                let arrived = loop {
                    let (at, current) = changed.recv_timeout(Duration::from_secs(2)).unwrap();
                    if current.as_deref() == Some(target.as_str()) {
                        break at;
                    }
                };
                latencies.push((arrived - sent).as_secs_f64() * 1000.0);
                thread::sleep(Duration::from_millis(300));
            }
            eprintln!("set → peek (ms): {latencies:.1?}");
            assert_eq!(current(&client.snapshot()), Some(original.as_str()));
        }
        // MASKI_VEADOTUBE_RESTART: alguien cierra y vuelve a abrir veadotube.
        if std::env::var_os("MASKI_VEADOTUBE_RESTART").is_some() {
            let instance = snapshot.instance.clone();
            eprintln!("reinicia veadotube ahora");
            let started = Instant::now();
            let mut lost: Option<Instant> = None;
            let mut previous = None;
            loop {
                let snapshot = client.snapshot();
                if lost.is_none() && snapshot.state != ClientState::Connected {
                    lost = Some(Instant::now());
                }
                // Cada estado intermedio, con su tiempo desde la desconexión.
                let seen = (snapshot.state.clone(), snapshot.instance.clone());
                if lost.is_some() && previous.as_ref() != Some(&seen) {
                    eprintln!(
                        "+{} ms: {:?} {:?}",
                        lost.map_or(0, |lost| lost.elapsed().as_millis()),
                        seen.0,
                        seen.1
                    );
                    previous = Some(seen);
                }
                if snapshot.instance.is_some() && snapshot.instance != instance && loaded(&snapshot)
                {
                    eprintln!(
                        "estados y miniaturas de {:?} {} ms después de perderlo",
                        snapshot.instance,
                        lost.map_or(0, |lost| lost.elapsed().as_millis())
                    );
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(60), "{snapshot:#?}");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
