//! Fuente veadotube: recibe por PipeWire el video de la instancia de arranque
//! más reciente (alfa premultiplicado), lo importa en la GPU y entrega al
//! servicio cada frame con el lienzo completo encajado al tamaño de salida.
//! Nunca abre la webcam ni carga modelos.
//!
//! El hilo `maski-veadotube` posee el bucle de PipeWire, el importador EGL y
//! los syncobj. Cada 250 ms busca la instancia (`veadotube::live_instances`),
//! el nodo de video cuyo cliente tiene su PID y, si cambia, vuelve a
//! conectar. Acepta DMA-BUF con sincronización explícita (veadotube) y
//! memoria compartida (el emisor sintético de las pruebas).
use crate::{
    frame_pool::FramePool,
    pipeline::{SharedStageMetrics, Stage, record_stage},
    resize::RgbaResizer,
    veadotube,
};
use fast_image_resize::FilterType;
use maski_linux::{
    dmabuf::{
        self, DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_BGRA8888,
        DRM_FORMAT_MOD_INVALID, DRM_FORMAT_RGBA8888, DmaBufFrame, GpuImporter,
    },
    syncobj::{DrmDevice, Syncobj},
};
use pipewire as pw;
use pw::{
    properties::properties,
    registry::GlobalObject,
    spa::{
        self,
        pod::{ChoiceValue, Object, Pod, Property, PropertyFlags, Value},
        sys as ss,
        utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle, SpaTypes},
    },
    types::ObjectType,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    os::fd::BorrowedFd,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

/// Sin frames durante este plazo se muestra el fondo de espera (decisión del
/// usuario, 15-10-2026). Tapa la pérdida de un frame al redimensionar.
const NO_SIGNAL_AFTER: Duration = Duration::from_secs(1);
/// Espera máxima de `poll`: sin señal, el servicio publica el fondo a sus FPS.
const POLL_INTERVAL: Duration = Duration::from_millis(15);
const RETARGET_INTERVAL: Duration = Duration::from_millis(250);
/// Entre reintentos de un stream que falló, para no insistir sobre veadotube.
const RECONNECT_BACKOFF: Duration = Duration::from_secs(1);
const ACQUIRE_TIMEOUT: Duration = Duration::from_millis(100);
/// Uno en la cola, uno en composición y uno en lectura, más margen.
const FRAME_SLOTS: usize = 4;

/// `SPA_META_SyncTimeline` y `SPA_PARAM_BUFFERS_metaType` (PipeWire ≥ 1.2) y
/// `SPA_VIDEO_FLAG_MODIFIER` (≥ 0.3.65): se declaran aquí para compilar con
/// los headers de Ubuntu 22.04 (0.3.48). En ejecución, veadotube ya exige un
/// PipeWire con sincronización explícita.
const SPA_META_SYNC_TIMELINE: u32 = 9;
const SPA_PARAM_BUFFERS_META_TYPE: u32 = 7;
const SPA_VIDEO_FLAG_MODIFIER: u32 = 1 << 2;
/// PipeWire ≥ 1.6: el emisor lo marca y el consumidor lo borra cuando
/// promete señalar el punto de liberación.
const SYNC_TIMELINE_UNSCHEDULED_RELEASE: u32 = 1;

#[repr(C)]
struct MetaSyncTimeline {
    flags: u32,
    padding: u32,
    acquire_point: u64,
    release_point: u64,
}

/// Formatos SPA aceptados, su formato DRM y el orden de sus bytes en RGBA.
const FORMATS: [(u32, u32, [usize; 4]); 4] = [
    (ss::SPA_VIDEO_FORMAT_BGRA, DRM_FORMAT_ARGB8888, [2, 1, 0, 3]),
    (ss::SPA_VIDEO_FORMAT_RGBA, DRM_FORMAT_ABGR8888, [0, 1, 2, 3]),
    (ss::SPA_VIDEO_FORMAT_ARGB, DRM_FORMAT_BGRA8888, [1, 2, 3, 0]),
    (ss::SPA_VIDEO_FORMAT_ABGR, DRM_FORMAT_RGBA8888, [3, 2, 1, 0]),
];

pub(crate) struct VeadotubeConfig {
    /// Prefijo de `node.name` del emisor: `veadotube-mini` y el futuro
    /// veadotube completo empiezan por `veadotube`.
    pub node_prefix: String,
    /// Carpeta de archivos de instancia; `None` si no hay `HOME`.
    pub instances_directory: Option<PathBuf>,
}

impl Default for VeadotubeConfig {
    fn default() -> Self {
        Self {
            node_prefix: "veadotube".into(),
            instances_directory: veadotube::instances_directory(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VeadotubeState {
    /// Ninguna instancia ni nodo de veadotube.
    NotFound,
    /// La instancia más reciente no publica video: falta activar su
    /// servidor PipeWire.
    NoPipeWireOutput,
    /// Nodo encontrado; negociando el formato.
    Connecting,
    /// Recibiendo frames.
    Streaming,
    /// El nodo quedó en error y sólo se recupera reiniciando veadotube.
    NodeError,
    /// PipeWire o la GPU no permiten recibir el video.
    Unavailable(String),
}

pub(crate) enum VeadotubePoll {
    Frame(Arc<Vec<u8>>),
    /// Sin frame nuevo todavía: se conserva la última salida.
    Pending,
    /// Más de `NO_SIGNAL_AFTER` sin frames: toca el fondo de espera.
    NoSignal,
}

/// Lo que el servicio publica una vez por segundo.
pub(crate) struct VeadotubeReport {
    pub state: VeadotubeState,
    pub fps: f64,
    /// El último frame no tiene transparencia: el fondo de veadotube no es
    /// «transparente».
    pub opaque: bool,
}

struct SharedStatus {
    state: Mutex<VeadotubeState>,
    /// Llegada del último frame leído (o el arranque): un frame descartado
    /// por una pausa también cuenta como señal.
    last_frame: Mutex<Instant>,
    /// Primer frame de la racha actual (sin huecos de `NO_SIGNAL_AFTER`).
    run_started: Mutex<Option<Instant>>,
    frames: AtomicU64,
    opaque: AtomicBool,
}

impl SharedStatus {
    fn set_state(&self, state: VeadotubeState) {
        if let Ok(mut current) = self.state.lock() {
            // Un error del nodo sólo se olvida al cambiar de nodo.
            *current = state;
        }
    }
}

pub(crate) struct VeadotubeSource {
    frames: Receiver<Arc<Vec<u8>>>,
    status: Arc<SharedStatus>,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
    reported_frames: u64,
    reported_at: Instant,
}

impl VeadotubeSource {
    /// `fps` son los de la salida: no se leen más frames que esos.
    /// `metrics` recibe el intervalo entre frames (captura) y el coste de
    /// importarlos y leerlos (decodificación).
    pub(crate) fn start(
        config: VeadotubeConfig,
        size: (u32, u32),
        fps: u32,
        metrics: Option<SharedStageMetrics>,
    ) -> Self {
        let (frames_tx, frames) = mpsc::sync_channel(1);
        let status = Arc::new(SharedStatus {
            state: Mutex::new(VeadotubeState::NotFound),
            last_frame: Mutex::new(Instant::now()),
            run_started: Mutex::new(None),
            frames: AtomicU64::new(0),
            opaque: AtomicBool::new(false),
        });
        let (quit, quit_rx) = pw::channel::channel();
        let thread_status = Arc::clone(&status);
        let thread = thread::Builder::new()
            .name("maski-veadotube".into())
            .spawn(move || {
                if let Err(error) = run(
                    config,
                    size,
                    fps,
                    frames_tx,
                    &thread_status,
                    metrics,
                    quit_rx,
                ) {
                    crate::diagnostics::record_error(&format!("veadotube: {error}"));
                    thread_status.set_state(VeadotubeState::Unavailable(error));
                }
            })
            .expect("no se pudo crear el hilo de veadotube");
        let now = Instant::now();
        Self {
            frames,
            status,
            quit,
            thread: Some(thread),
            reported_frames: 0,
            reported_at: now,
        }
    }

    /// Espera el siguiente frame como mucho `POLL_INTERVAL` y sin pasar de
    /// `deadline`: sin señal, el servicio publica el fondo de espera a sus
    /// FPS y no puede esperar más.
    pub(crate) fn poll(&mut self, deadline: Option<Instant>) -> VeadotubePoll {
        let timeout = deadline.map_or(POLL_INTERVAL, |deadline| {
            deadline
                .saturating_duration_since(Instant::now())
                .min(POLL_INTERVAL)
        });
        match self.frames.recv_timeout(timeout) {
            Ok(frame) => VeadotubePoll::Frame(frame),
            Err(error) => {
                // Si el hilo terminó, recv no espera: se duerme igualmente
                // para que el servicio no gire en vacío.
                if error == RecvTimeoutError::Disconnected {
                    thread::sleep(timeout);
                }
                let last_frame = self
                    .status
                    .last_frame
                    .lock()
                    .map(|instant| *instant)
                    .unwrap_or_else(|_| Instant::now());
                if last_frame.elapsed() >= NO_SIGNAL_AFTER {
                    VeadotubePoll::NoSignal
                } else {
                    VeadotubePoll::Pending
                }
            }
        }
    }

    /// Descarta los frames en cola (pausa).
    pub(crate) fn drain(&self) {
        while self.frames.try_recv().is_ok() {}
    }

    pub(crate) fn report(&mut self) -> VeadotubeReport {
        let frames = self.status.frames.load(Ordering::Acquire);
        // Al volver la señal, la ventana empieza en el primer frame: medida
        // desde el informe anterior, el primer segundo parecería lento. Una
        // racha de menos de 0,5 s no se mide (0 FPS: sin medida).
        let since = self
            .status
            .run_started
            .lock()
            .ok()
            .and_then(|started| *started)
            .map_or(self.reported_at, |started| started.max(self.reported_at));
        let elapsed = since.elapsed().as_secs_f64();
        let fps = if elapsed >= 0.5 {
            frames.saturating_sub(self.reported_frames) as f64 / elapsed
        } else {
            0.0
        };
        self.reported_frames = frames;
        self.reported_at = Instant::now();
        VeadotubeReport {
            state: self
                .status
                .state
                .lock()
                .map(|state| state.clone())
                .unwrap_or(VeadotubeState::NotFound),
            fps,
            opaque: self.status.opaque.load(Ordering::Acquire),
        }
    }
}

impl Drop for VeadotubeSource {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Nodo de video de veadotube visto en el registro.
struct GraphNode {
    serial: u64,
    client: Option<u32>,
    global: GlobalObject<pw::properties::PropertiesBox>,
}

#[derive(Default)]
struct Graph {
    nodes: HashMap<u32, GraphNode>,
    /// PID de cada cliente PipeWire.
    clients: HashMap<u32, u32>,
}

/// Nodo al que conectar o el motivo para no hacerlo.
fn choose_target(graph: &Graph, config: &VeadotubeConfig) -> Result<u32, VeadotubeState> {
    let instances = config
        .instances_directory
        .as_deref()
        .map(|directory| veadotube::live_instances(directory, SystemTime::now()))
        .unwrap_or_default();
    let newest_node = |nodes: &mut dyn Iterator<Item = (&u32, &GraphNode)>| {
        nodes.max_by_key(|(_, node)| node.serial).map(|(id, _)| *id)
    };
    match veadotube::newest(&instances) {
        // Varias instancias comparten node.name: se elige por el PID.
        Some(instance) => newest_node(&mut graph.nodes.iter().filter(|(_, node)| {
            node.client
                .and_then(|client| graph.clients.get(&client))
                .is_some_and(|pid| *pid == instance.pid)
        }))
        .ok_or(VeadotubeState::NoPipeWireOutput),
        // Sin archivo de instancia (otra carpeta de datos): el nodo más nuevo.
        None => newest_node(&mut graph.nodes.iter()).ok_or(VeadotubeState::NotFound),
    }
}

/// Los listeners se sueltan antes que sus objetos (orden de declaración).
struct Connection {
    node: u32,
    _node_proxy: Option<(pw::node::NodeListener, pw::node::Node)>,
    _listener: pw::stream::StreamListener<()>,
    stream: pw::stream::StreamRc,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Desconectar con el listener vivo entrega los remove_buffer: el
        // consumidor suelta sus imágenes y syncobj.
        let _ = self.stream.disconnect();
    }
}

/// Formato negociado: SPA, tamaño del lienzo y modificador si es DMA-BUF.
#[derive(Clone, Copy)]
struct Negotiated {
    spa_format: u32,
    width: u32,
    height: u32,
    modifier: Option<u64>,
}

/// Decide qué frames se leen para no pasar de los FPS de salida cuando
/// veadotube va más rápido («sincronizado» sigue la frecuencia del monitor).
struct FrameGate {
    interval: Duration,
    next_due: Option<Instant>,
}

impl FrameGate {
    fn new(fps: u32) -> Self {
        Self {
            interval: Duration::from_secs_f64(1.0 / f64::from(fps.max(1))),
            next_due: None,
        }
    }

    /// Admite el frame que llega en `arrived` si toca, con un margen de un
    /// cuarto de intervalo para el jitter. El plazo avanza un intervalo por
    /// frame admitido (a 75 Hz sale una media de 30 FPS) pero nunca queda
    /// más de ⅛ de intervalo por detrás del frame admitido: tras una pausa o
    /// con veadotube más lento no pasan ráfagas.
    fn admit(&mut self, arrived: Instant) -> bool {
        let margin = self.interval / 4;
        if self.next_due.is_some_and(|due| arrived + margin < due) {
            return false;
        }
        let next = self.next_due.unwrap_or(arrived) + self.interval;
        self.next_due = Some(next.max(arrived + self.interval - margin / 2));
        true
    }
}

/// Estado del consumidor; sólo vive en el hilo de PipeWire.
struct Consumer {
    size: (u32, u32),
    gate: FrameGate,
    gpu: Option<(GpuImporter, DrmDevice)>,
    syncs: HashMap<u64, (Syncobj, Syncobj)>,
    format: Option<Negotiated>,
    pool: FramePool,
    frames_tx: SyncSender<Arc<Vec<u8>>>,
    status: Arc<SharedStatus>,
    metrics: Option<SharedStageMetrics>,
    last_arrival: Option<Instant>,
    resizer: RgbaResizer,
    canvas: Vec<u8>,
    fitted: Vec<u8>,
    reported_error: bool,
}

fn run(
    config: VeadotubeConfig,
    size: (u32, u32),
    fps: u32,
    frames_tx: SyncSender<Arc<Vec<u8>>>,
    status: &Arc<SharedStatus>,
    metrics: Option<SharedStageMetrics>,
    quit_rx: pw::channel::Receiver<()>,
) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)
        .map_err(|error| format!("PipeWire no disponible: {error}"))?;
    let context = pw::context::ContextRc::new(&mainloop, None)
        .map_err(|error| format!("PipeWire no disponible: {error}"))?;
    let core = context
        .connect_rc(None)
        .map_err(|error| format!("No se pudo conectar con PipeWire: {error}"))?;
    let registry = core
        .get_registry_rc()
        .map_err(|error| format!("Sin registro de PipeWire: {error}"))?;

    // veadotube sólo entrega DMA-BUF: sin GPU utilizable sólo queda la
    // memoria compartida y se explica si la negociación falla.
    let (gpu, gpu_error) = match GpuImporter::new(None) {
        Ok(importer) => match DrmDevice::open(importer.render_node()) {
            Ok(drm) if drm.supports_timeline() => (Some((importer, drm)), None),
            Ok(_) => (
                None,
                Some("el nodo DRM no admite syncobj timeline".to_string()),
            ),
            Err(error) => (None, Some(format!("no se pudo abrir el nodo DRM: {error}"))),
        },
        Err(error) => (None, Some(error)),
    };
    let formats = format_pods(gpu.as_ref().map(|(importer, _)| importer));
    let consumer = Rc::new(RefCell::new(Consumer {
        size,
        gate: FrameGate::new(fps),
        gpu,
        syncs: HashMap::new(),
        format: None,
        pool: FramePool::new(FRAME_SLOTS, size.0 as usize * size.1 as usize * 4),
        frames_tx,
        status: Arc::clone(status),
        metrics,
        last_arrival: None,
        resizer: RgbaResizer::default(),
        canvas: Vec::new(),
        fitted: Vec::new(),
        reported_error: false,
    }));

    let graph = Rc::new(RefCell::new(Graph::default()));
    let prefix = config.node_prefix.clone();
    let graph_added = Rc::clone(&graph);
    let graph_removed = Rc::clone(&graph);
    let _registry_listener = registry
        .add_listener_local()
        .global(move |global| {
            let Some(props) = global.props else {
                return;
            };
            match global.type_ {
                ObjectType::Node
                    if props.get("media.class") == Some("Stream/Output/Video")
                        && props
                            .get("node.name")
                            .is_some_and(|name| name.starts_with(&prefix)) =>
                {
                    let serial = props
                        .get("object.serial")
                        .and_then(|serial| serial.parse().ok())
                        .unwrap_or(u64::from(global.id));
                    let client = props.get("client.id").and_then(|id| id.parse().ok());
                    graph_added.borrow_mut().nodes.insert(
                        global.id,
                        GraphNode {
                            serial,
                            client,
                            global: global.to_owned(),
                        },
                    );
                }
                ObjectType::Client => {
                    // El PID del socket es fiable; el que declara la app, no tanto.
                    let pid = props
                        .get("pipewire.sec.pid")
                        .or_else(|| props.get("application.process.id"))
                        .and_then(|pid| pid.parse().ok());
                    if let Some(pid) = pid {
                        graph_added.borrow_mut().clients.insert(global.id, pid);
                    }
                }
                _ => {}
            }
        })
        .global_remove(move |id| {
            let mut graph = graph_removed.borrow_mut();
            graph.nodes.remove(&id);
            graph.clients.remove(&id);
        })
        .register();

    let connection = Rc::new(RefCell::new(None::<Connection>));
    // El stream pide reconectar (target desaparecido) o el nodo falló.
    let reconnect = Rc::new(Cell::new(false));
    let node_error = Rc::new(Cell::new(false));
    let gpu_error = Rc::new(gpu_error);
    let last_attempt = Cell::new(None::<Instant>);
    let timer = {
        let core = core.clone();
        let registry = registry.clone();
        let consumer = Rc::clone(&consumer);
        let connection = Rc::clone(&connection);
        let graph = Rc::clone(&graph);
        let reconnect = Rc::clone(&reconnect);
        let node_error = Rc::clone(&node_error);
        let gpu_error = Rc::clone(&gpu_error);
        let status = Arc::clone(status);
        mainloop.loop_().add_timer(move |_| {
            let target = choose_target(&graph.borrow(), &config);
            let current = connection
                .borrow()
                .as_ref()
                .map(|connection| connection.node);
            let target_node = target.as_ref().ok().copied();
            if current == target_node {
                // Un nodo en error no se recupera: se espera a que veadotube
                // se reinicie y publique otro.
                if node_error.get() {
                    status.set_state(VeadotubeState::NodeError);
                    return;
                }
                // Sin nodo al que conectar el motivo puede cambiar: al
                // cerrarse, veadotube quita su nodo y después su archivo de
                // instancia.
                if let Err(state) = target {
                    status.set_state(state);
                    return;
                }
                if !reconnect.get()
                    || last_attempt
                        .get()
                        .is_some_and(|attempt| attempt.elapsed() < RECONNECT_BACKOFF)
                {
                    return;
                }
            }
            // Soltar el stream dispara remove_buffer: ningún préstamo activo.
            let previous = connection.borrow_mut().take();
            drop(previous);
            reconnect.set(false);
            node_error.set(false);
            match target {
                Ok(node) => {
                    let global = graph
                        .borrow()
                        .nodes
                        .get(&node)
                        .map(|node| (node.serial, node.global.to_owned()));
                    let Some((serial, global)) = global else {
                        return;
                    };
                    status.set_state(VeadotubeState::Connecting);
                    last_attempt.set(Some(Instant::now()));
                    match connect(
                        &core,
                        &registry,
                        &global,
                        serial,
                        &formats,
                        &consumer,
                        (&reconnect, &node_error, &gpu_error),
                    ) {
                        Ok(new) => *connection.borrow_mut() = Some(new),
                        Err(error) => {
                            status.set_state(VeadotubeState::Unavailable(error));
                            reconnect.set(true);
                        }
                    }
                }
                Err(state) => status.set_state(state),
            }
        })
    };
    timer
        .update_timer(Some(Duration::from_millis(1)), Some(RETARGET_INTERVAL))
        .into_result()
        .map_err(|error| format!("No se pudo programar la búsqueda: {error}"))?;

    let quit_loop = mainloop.clone();
    let _quit = quit_rx.attach(mainloop.loop_(), move |()| quit_loop.quit());
    mainloop.run();
    // El stream primero (sus buffers), después el importador en este hilo.
    connection.borrow_mut().take();
    drop(timer);
    drop(consumer);
    Ok(())
}

/// Banderas que el stream y el nodo comparten con la búsqueda: reconectar,
/// nodo en error y, si no hay GPU, el motivo.
type ConnectionFlags<'a> = (
    &'a Rc<Cell<bool>>,
    &'a Rc<Cell<bool>>,
    &'a Rc<Option<String>>,
);

fn connect(
    core: &pw::core::CoreRc,
    registry: &pw::registry::RegistryRc,
    global: &GlobalObject<pw::properties::PropertiesBox>,
    serial: u64,
    formats: &[Vec<u8>],
    consumer: &Rc<RefCell<Consumer>>,
    (reconnect, node_error, gpu_error): ConnectionFlags<'_>,
) -> Result<Connection, String> {
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "maski-veadotube",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::NODE_NAME => "maski-veadotube",
            // Sólo este nodo: nunca otra fuente de video por defecto.
            "target.object" => serial.to_string(),
            "node.dont-fallback" => "true",
            "node.dont-reconnect" => "true",
        },
    )
    .map_err(|error| format!("No se pudo crear el stream: {error}"))?;
    let format_consumer = Rc::clone(consumer);
    let remove_consumer = Rc::clone(consumer);
    let process_consumer = Rc::clone(consumer);
    let state_reconnect = Rc::clone(reconnect);
    let state_gpu_error = Rc::clone(gpu_error);
    let state_status = Arc::clone(&consumer.borrow().status);
    let listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |_, _, _, state| {
            if let pw::stream::StreamState::Error(message) = state {
                // «defined target not found»: veadotube se cerró. Se vuelve a
                // buscar; sin GPU, la negociación con veadotube nunca prospera.
                match state_gpu_error.as_ref() {
                    Some(error) if message.contains("no more input formats") => state_status
                        .set_state(VeadotubeState::Unavailable(format!(
                            "La GPU no puede importar el video de veadotube: {error}"
                        ))),
                    _ => state_reconnect.set(true),
                }
            }
        })
        .param_changed(move |stream, _, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != ss::SPA_PARAM_Format {
                return;
            }
            let mut info = spa::param::video::VideoInfoRaw::default();
            if info.parse(param).is_err() {
                return;
            }
            let has_modifier = info.flags().bits() & SPA_VIDEO_FLAG_MODIFIER != 0;
            format_consumer.borrow_mut().set_format(Negotiated {
                spa_format: info.format().as_raw(),
                width: info.size().width,
                height: info.size().height,
                modifier: has_modifier.then(|| info.modifier()),
            });
            let owned = buffer_pods(has_modifier);
            let mut pods = owned
                .iter()
                .filter_map(|bytes| Pod::from_bytes(bytes))
                .collect::<Vec<_>>();
            let _ = stream.update_params(&mut pods);
        })
        .remove_buffer(move |_, _, buffer| {
            // SAFETY: PipeWire entrega un pw_buffer válido durante la llamada.
            let key = unsafe { (*buffer).buffer } as u64;
            remove_consumer.borrow_mut().forget(key);
        })
        .process(move |stream, _| {
            let mut consumer = process_consumer.borrow_mut();
            // Sólo se lee el más reciente; los demás se devuelven ya.
            let mut newest: *mut pw::sys::pw_buffer = std::ptr::null_mut();
            loop {
                // SAFETY: dequeue/queue en el callback de proceso del stream.
                let buffer = unsafe { stream.dequeue_raw_buffer() };
                if buffer.is_null() {
                    break;
                }
                if !newest.is_null() {
                    // SAFETY: buffer recién sacado de la cola de este stream.
                    unsafe {
                        consumer.release_unread(newest);
                        stream.queue_raw_buffer(newest);
                    }
                }
                newest = buffer;
            }
            if !newest.is_null() {
                // SAFETY: ídem; se devuelve después de leerlo.
                unsafe {
                    consumer.read(newest);
                    stream.queue_raw_buffer(newest);
                }
            }
        })
        .register()
        .map_err(|error| format!("No se pudo escuchar el stream: {error}"))?;
    let mut pods = formats
        .iter()
        .filter_map(|bytes| Pod::from_bytes(bytes))
        .collect::<Vec<_>>();
    stream
        .connect(
            spa::utils::Direction::Input,
            None,
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut pods,
        )
        .map_err(|error| format!("No se pudo conectar el stream: {error}"))?;
    // Un nodo en estado de error no se recupera solo: se avisa.
    let node_proxy = registry.bind::<pw::node::Node, _>(global).ok().map(|node| {
        let error = Rc::clone(node_error);
        let listener = node
            .add_listener_local()
            .info(move |info| {
                if let pw::node::NodeState::Error(_) = info.state() {
                    error.set(true);
                }
            })
            .register();
        (listener, node)
    });
    Ok(Connection {
        node: global.id,
        _node_proxy: node_proxy,
        _listener: listener,
        stream,
    })
}

impl Consumer {
    fn set_format(&mut self, format: Negotiated) {
        if let Some((importer, _)) = self.gpu.as_mut() {
            importer.forget_all();
        }
        self.syncs.clear();
        self.format = Some(format);
    }

    fn forget(&mut self, key: u64) {
        if let Some((importer, _)) = self.gpu.as_mut() {
            importer.forget(key);
        }
        self.syncs.remove(&key);
    }

    /// Syncobj de adquisición y liberación del buffer, importados una vez.
    /// SAFETY: `buffer` debe ser un buffer vivo de este stream.
    unsafe fn timeline(
        &mut self,
        buffer: *mut pw::sys::pw_buffer,
    ) -> Option<(u64, *mut MetaSyncTimeline)> {
        // SAFETY: lo garantiza quien llama.
        let spa_buffer = unsafe { (*buffer).buffer };
        let key = spa_buffer as u64;
        // SAFETY: búsqueda de meta en un spa_buffer válido.
        let timeline = unsafe {
            ss::spa_buffer_find_meta_data(
                spa_buffer,
                SPA_META_SYNC_TIMELINE,
                size_of::<MetaSyncTimeline>(),
            )
        } as *mut MetaSyncTimeline;
        // SAFETY: datas tiene n_datas elementos.
        let datas = unsafe {
            std::slice::from_raw_parts((*spa_buffer).datas, (*spa_buffer).n_datas as usize)
        };
        if timeline.is_null() || datas.len() < 3 {
            return None;
        }
        let (_, drm) = self.gpu.as_ref()?;
        let mut failure = None;
        if let std::collections::hash_map::Entry::Vacant(entry) = self.syncs.entry(key) {
            // Los dos últimos datos son los syncobj de adquisición y liberación.
            // SAFETY: descriptores de PipeWire abiertos mientras viva el buffer.
            let (acquire, release) = unsafe {
                (
                    BorrowedFd::borrow_raw(datas[datas.len() - 2].fd as i32),
                    BorrowedFd::borrow_raw(datas[datas.len() - 1].fd as i32),
                )
            };
            match drm
                .import_syncobj(acquire)
                .and_then(|acquire| Ok((acquire, drm.import_syncobj(release)?)))
            {
                Ok(pair) => {
                    entry.insert(pair);
                }
                Err(error) => failure = Some(error),
            }
        }
        if let Some(error) = failure {
            self.report_error(&format!("syncobj del buffer: {error}"));
            return None;
        }
        Some((key, timeline))
    }

    /// Promete y señala la liberación de un buffer que no se va a leer.
    /// SAFETY: `buffer` debe ser un buffer vivo de este stream.
    unsafe fn release_unread(&mut self, buffer: *mut pw::sys::pw_buffer) {
        // SAFETY: lo garantiza quien llama.
        if let Some((key, timeline)) = unsafe { self.timeline(buffer) } {
            // SAFETY: meta del buffer, válida mientras esté fuera de la cola.
            unsafe { self.signal_release(key, &mut *timeline) };
        }
    }

    fn signal_release(&mut self, key: u64, timeline: &mut MetaSyncTimeline) {
        timeline.flags &= !SYNC_TIMELINE_UNSCHEDULED_RELEASE;
        if let Some((_, release)) = self.syncs.get(&key)
            && let Err(error) = release.signal(timeline.release_point)
        {
            self.report_error(&format!("señal de liberación: {error}"));
        }
    }

    /// Lee el buffer más reciente al siguiente slot y lo entrega al servicio.
    /// SAFETY: `buffer` debe ser un buffer vivo de este stream.
    unsafe fn read(&mut self, buffer: *mut pw::sys::pw_buffer) {
        let arrived = Instant::now();
        if let (Some(metrics), Some(previous)) = (&self.metrics, self.last_arrival) {
            record_stage(metrics, Stage::Capture, arrived - previous);
        }
        self.last_arrival = Some(arrived);
        // Por encima de los FPS de salida, el frame se libera sin leerlo y
        // sólo cuenta como recibido; los leídos mantienen la señal.
        if !self.gate.admit(arrived) {
            self.status.frames.fetch_add(1, Ordering::AcqRel);
            // SAFETY: lo garantiza quien llama.
            unsafe { self.release_unread(buffer) };
            return;
        }
        // SAFETY: lo garantiza quien llama.
        let timeline = unsafe { self.timeline(buffer) };
        if let Some((key, timeline)) = timeline {
            // SAFETY: meta válida mientras el buffer esté fuera de la cola.
            let point = unsafe { (*timeline).acquire_point };
            let waited = self
                .syncs
                .get(&key)
                .map(|(acquire, _)| acquire.wait(point, ACQUIRE_TIMEOUT));
            if let Some(Err(error)) = waited {
                self.report_error(&format!("espera de adquisición: {error}"));
            } else {
                // SAFETY: ídem.
                unsafe { self.read_into_slot(buffer) };
            }
            // Siempre, también si no se leyó: el emisor reutiliza el buffer.
            // SAFETY: ídem.
            unsafe { self.signal_release(key, &mut *timeline) };
        } else {
            // DMA-BUF sin meta (sincronización implícita) o memoria compartida.
            // SAFETY: ídem.
            unsafe { self.read_into_slot(buffer) };
        }
    }

    /// SAFETY: `buffer` debe ser un buffer vivo de este stream.
    unsafe fn read_into_slot(&mut self, buffer: *mut pw::sys::pw_buffer) {
        let Some(format) = self.format else {
            return;
        };
        // SAFETY: lo garantiza quien llama.
        let spa_buffer = unsafe { (*buffer).buffer };
        let key = spa_buffer as u64;
        // SAFETY: datas tiene n_datas elementos.
        let datas = unsafe {
            std::slice::from_raw_parts((*spa_buffer).datas, (*spa_buffer).n_datas as usize)
        };
        let Some(data) = datas.first() else {
            return;
        };
        let size = self.size;
        let Self {
            pool,
            gpu,
            resizer,
            canvas,
            fitted,
            ..
        } = self;
        // Sin slot libre (el servicio va atrasado) se descarta el frame.
        let Some(slot) = pool.acquire() else {
            return;
        };
        let output = Arc::get_mut(slot).expect("slot exclusivo del pool");
        let result = match data.type_ {
            ss::SPA_DATA_DmaBuf => {
                let fourcc = FORMATS
                    .iter()
                    .find(|(spa, _, _)| *spa == format.spa_format)
                    .map(|(_, fourcc, _)| *fourcc);
                match (gpu.as_mut(), fourcc) {
                    (Some((importer, _)), Some(fourcc)) => {
                        // SAFETY: chunk y descriptor válidos mientras viva el buffer.
                        let chunk = unsafe { &*data.chunk };
                        let imported = if importer.is_imported(key) {
                            Ok(())
                        } else {
                            importer.import(
                                key,
                                &DmaBufFrame {
                                    // SAFETY: descriptor de PipeWire abierto.
                                    fd: unsafe { BorrowedFd::borrow_raw(data.fd as i32) },
                                    width: format.width,
                                    height: format.height,
                                    fourcc,
                                    modifier: format.modifier.unwrap_or(DRM_FORMAT_MOD_INVALID),
                                    offset: chunk.offset,
                                    stride: chunk.stride as u32,
                                },
                            )
                        };
                        imported.and_then(|()| importer.read_fitted(key, size, output))
                    }
                    _ => Err("DMA-BUF sin GPU o en un formato desconocido".into()),
                }
            }
            ss::SPA_DATA_MemFd | ss::SPA_DATA_MemPtr if !data.data.is_null() => {
                // SAFETY: memoria mapeada por PipeWire (MAP_BUFFERS) de maxsize bytes.
                let mapped = unsafe {
                    std::slice::from_raw_parts(data.data as *const u8, data.maxsize as usize)
                };
                // SAFETY: chunk válido mientras viva el buffer.
                let chunk = unsafe { &*data.chunk };
                read_shared(
                    mapped,
                    chunk.offset as usize,
                    chunk.stride.max(0) as usize,
                    format,
                    (canvas, fitted, resizer),
                    size,
                    output,
                )
            }
            _ => Err("tipo de buffer no admitido".into()),
        };
        match result {
            Ok(()) => {
                if let (Some(metrics), Some(arrived)) = (&self.metrics, self.last_arrival) {
                    // Espera de adquisición, importación y lectura.
                    record_stage(metrics, Stage::Decode, arrived.elapsed());
                }
                let opaque = is_opaque(output, (format.width, format.height), size);
                let frame = Arc::clone(slot);
                self.status.opaque.store(opaque, Ordering::Release);
                self.status.frames.fetch_add(1, Ordering::AcqRel);
                let now = Instant::now();
                if let (Ok(mut last_frame), Ok(mut run_started)) = (
                    self.status.last_frame.lock(),
                    self.status.run_started.lock(),
                ) {
                    if run_started.is_none() || now - *last_frame >= NO_SIGNAL_AFTER {
                        *run_started = Some(now);
                    }
                    *last_frame = now;
                }
                self.status.set_state(VeadotubeState::Streaming);
                let _ = self.frames_tx.try_send(frame);
            }
            Err(error) => self.report_error(&error),
        }
    }

    /// Registra el primer error de cada conexión sin inundar el diagnóstico.
    fn report_error(&mut self, error: &str) {
        if !self.reported_error {
            self.reported_error = true;
            crate::diagnostics::record_error(&format!("veadotube: {error}"));
        }
    }
}

/// Copia un frame de memoria compartida a RGBA y encaja el lienzo completo.
fn read_shared(
    mapped: &[u8],
    offset: usize,
    stride: usize,
    format: Negotiated,
    (canvas, fitted, resizer): (&mut Vec<u8>, &mut Vec<u8>, &mut RgbaResizer),
    size: (u32, u32),
    output: &mut [u8],
) -> Result<(), String> {
    let (width, height) = (format.width as usize, format.height as usize);
    let stride = if stride == 0 { width * 4 } else { stride };
    let order = FORMATS
        .iter()
        .find(|(spa, _, _)| *spa == format.spa_format)
        .map(|(_, _, order)| *order)
        .ok_or("formato de memoria compartida desconocido")?;
    let end = height
        .checked_sub(1)
        .and_then(|rows| offset.checked_add(rows * stride + width * 4))
        .ok_or("frame vacío")?;
    if width == 0 || stride < width * 4 || end > mapped.len() {
        return Err("frame de memoria compartida fuera de límites".into());
    }
    canvas.resize(width * height * 4, 0);
    for (row, target) in canvas.chunks_exact_mut(width * 4).enumerate() {
        let source = &mapped[offset + row * stride..][..width * 4];
        for (pixel, rgba) in source.chunks_exact(4).zip(target.chunks_exact_mut(4)) {
            for (channel, value) in rgba.iter_mut().enumerate() {
                *value = pixel[order[channel]];
            }
        }
    }
    let (x, y, fit_width, fit_height) = dmabuf::contain_rect((format.width, format.height), size);
    let fitted_pixels = if (fit_width, fit_height) == (format.width, format.height) {
        &canvas[..]
    } else {
        fitted.resize(fit_width as usize * fit_height as usize * 4, 0);
        resizer.resize_into(
            canvas,
            (format.width, format.height),
            fitted,
            (fit_width, fit_height),
            FilterType::Bilinear,
        )?;
        &fitted[..]
    };
    output.fill(0);
    let row_bytes = size.0 as usize * 4;
    for (row, source) in fitted_pixels
        .chunks_exact(fit_width as usize * 4)
        .enumerate()
    {
        let start = (y as usize + row) * row_bytes + x as usize * 4;
        output[start..start + source.len()].copy_from_slice(source);
    }
    Ok(())
}

/// Muestrea el alfa dentro del lienzo encajado (los márgenes siempre son
/// transparentes): todo 255 indica fondo «coloreado» en veadotube.
fn is_opaque(output: &[u8], canvas: (u32, u32), size: (u32, u32)) -> bool {
    let (x, y, width, height) = dmabuf::contain_rect(canvas, size);
    if width == 0 || height == 0 {
        return false;
    }
    let row_bytes = size.0 as usize * 4;
    (0..height as usize).step_by(7).all(|row| {
        let start = (y as usize + row) * row_bytes + x as usize * 4;
        output[start..start + width as usize * 4]
            .chunks_exact(4)
            .step_by(13)
            .all(|pixel| pixel[3] == 255)
    })
}

fn serialize(value: Value) -> Vec<u8> {
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &value)
        .map(|(cursor, _)| cursor.into_inner())
        .unwrap_or_default()
}

fn enum_format(spa_format: u32, modifiers: Option<&[u64]>) -> Vec<u8> {
    let mut properties = vec![
        Property::new(
            ss::SPA_FORMAT_mediaType,
            Value::Id(Id(ss::SPA_MEDIA_TYPE_video)),
        ),
        Property::new(
            ss::SPA_FORMAT_mediaSubtype,
            Value::Id(Id(ss::SPA_MEDIA_SUBTYPE_raw)),
        ),
        Property::new(ss::SPA_FORMAT_VIDEO_format, Value::Id(Id(spa_format))),
        Property::new(
            ss::SPA_FORMAT_VIDEO_size,
            Value::Choice(ChoiceValue::Rectangle(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: Rectangle {
                        width: 1920,
                        height: 1080,
                    },
                    min: Rectangle {
                        width: 1,
                        height: 1,
                    },
                    max: Rectangle {
                        width: 8192,
                        height: 8192,
                    },
                },
            ))),
        ),
        // veadotube anuncia 0/1 (variable) y marca el ritmo.
        Property::new(
            ss::SPA_FORMAT_VIDEO_framerate,
            Value::Choice(ChoiceValue::Fraction(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: Fraction { num: 0, denom: 1 },
                    min: Fraction { num: 0, denom: 1 },
                    max: Fraction {
                        num: 1000,
                        denom: 1,
                    },
                },
            ))),
        ),
    ];
    if let Some(modifiers) = modifiers {
        let mut modifier = Property::new(
            ss::SPA_FORMAT_VIDEO_modifier,
            Value::Choice(ChoiceValue::Long(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Enum {
                    default: modifiers[0] as i64,
                    alternatives: modifiers.iter().map(|modifier| *modifier as i64).collect(),
                },
            ))),
        );
        modifier.flags = PropertyFlags::MANDATORY | PropertyFlags::DONT_FIXATE;
        properties.push(modifier);
    }
    serialize(Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ss::SPA_PARAM_EnumFormat,
        properties,
    }))
}

/// Primero DMA-BUF con los modificadores que EGL lee; después memoria
/// compartida, que veadotube no ofrece pero el emisor de pruebas sí.
fn format_pods(importer: Option<&GpuImporter>) -> Vec<Vec<u8>> {
    let mut pods = Vec::new();
    if let Some(importer) = importer {
        for (spa_format, fourcc, _) in FORMATS {
            let modifiers = importer.modifiers(fourcc);
            if !modifiers.is_empty() {
                pods.push(enum_format(spa_format, Some(&modifiers)));
            }
        }
    }
    for (spa_format, _, _) in FORMATS {
        pods.push(enum_format(spa_format, None));
    }
    pods
}

fn meta_pod(meta_type: u32, size: usize) -> Vec<u8> {
    serialize(Value::Object(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ss::SPA_PARAM_Meta,
        properties: vec![
            Property::new(ss::SPA_PARAM_META_type, Value::Id(Id(meta_type))),
            Property::new(ss::SPA_PARAM_META_size, Value::Int(size as i32)),
        ],
    }))
}

fn buffers_pod(data_types: i32, explicit_sync: bool) -> Vec<u8> {
    let mut properties = vec![
        Property::new(
            ss::SPA_PARAM_BUFFERS_buffers,
            Value::Choice(ChoiceValue::Int(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: 4,
                    min: 2,
                    max: 16,
                },
            ))),
        ),
        Property::new(
            ss::SPA_PARAM_BUFFERS_dataType,
            Value::Choice(ChoiceValue::Int(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Flags {
                    default: data_types,
                    flags: vec![data_types],
                },
            ))),
        ),
    ];
    if explicit_sync {
        let mut meta = Property::new(
            SPA_PARAM_BUFFERS_META_TYPE,
            Value::Int(1 << SPA_META_SYNC_TIMELINE),
        );
        meta.flags = PropertyFlags::MANDATORY;
        properties.push(meta);
    }
    serialize(Value::Object(Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ss::SPA_PARAM_Buffers,
        properties,
    }))
}

/// Con DMA-BUF se prefiere la sincronización explícita (veadotube la
/// exige) y se admite la implícita de otros emisores.
fn buffer_pods(dmabuf: bool) -> Vec<Vec<u8>> {
    let mut pods = vec![meta_pod(
        ss::SPA_META_Header,
        size_of::<ss::spa_meta_header>(),
    )];
    if dmabuf {
        let data_types = 1 << ss::SPA_DATA_DmaBuf;
        pods.push(meta_pod(
            SPA_META_SYNC_TIMELINE,
            size_of::<MetaSyncTimeline>(),
        ));
        pods.push(buffers_pod(data_types, true));
        pods.push(buffers_pod(data_types, false));
    } else {
        pods.push(buffers_pod(
            (1 << ss::SPA_DATA_MemFd) | (1 << ss::SPA_DATA_MemPtr),
            false,
        ));
    }
    pods
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::AtomicU64 as Counter,
        time::{Duration, UNIX_EPOCH},
    };

    static NEXT_DIRECTORY: Counter = Counter::new(0);
    pub(crate) struct TempDirectory(pub(crate) PathBuf);
    impl TempDirectory {
        pub(crate) fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "maski-veadotube-source-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// Archivo de instancia vivo, como el que escribe veadotube.
        pub(crate) fn write_instance(&self, launch: u64, pid: u32) {
            let id = format!("mini-{launch:016x}-{pid:08x}");
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs_f64();
            fs::write(
                self.0.join(&id),
                format!(r#"{{"time":{time},"name":"veadotube mini","id":"{id}","version":"2.2","language":"en"}}"#),
            )
            .unwrap();
        }
    }
    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn negotiated(spa_format: u32, width: u32, height: u32) -> Negotiated {
        Negotiated {
            spa_format,
            width,
            height,
            modifier: None,
        }
    }

    /// Milisegundos de los frames que admite un `FrameGate` de 30 FPS.
    fn admitted(arrivals: impl IntoIterator<Item = f64>) -> Vec<f64> {
        let start = Instant::now();
        let mut gate = FrameGate::new(30);
        arrivals
            .into_iter()
            .filter(|ms| gate.admit(start + Duration::from_secs_f64(ms / 1000.0)))
            .collect()
    }

    /// Llegadas a `hz` durante `seconds` desde `from_ms`.
    fn every(hz: f64, seconds: f64, from_ms: f64) -> Vec<f64> {
        (0..(hz * seconds) as usize)
            .map(|frame| from_ms + frame as f64 * 1000.0 / hz)
            .collect()
    }

    fn shortest_gap(frames: &[f64]) -> f64 {
        frames
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .fold(f64::INFINITY, f64::min)
    }

    #[test]
    fn caps_a_faster_veadotube_at_the_output_fps() {
        // «Sincronizado» sigue la frecuencia del monitor.
        for hz in [60.0, 75.0, 144.0] {
            let frames = admitted(every(hz, 10.0, 0.0));
            assert!(
                (299..=301).contains(&frames.len()),
                "{hz} Hz: {} frames en 10 s",
                frames.len()
            );
            assert!(shortest_gap(&frames) >= 25.0, "{hz} Hz: {frames:?}");
        }
        // Tras 2 s sin frames, sin ráfaga al volver.
        let mut arrivals = every(60.0, 1.0, 0.0);
        arrivals.extend(every(60.0, 1.0, 3000.0));
        let frames = admitted(arrivals);
        assert_eq!(frames.iter().filter(|ms| **ms >= 3000.0).count(), 30);
        assert!(shortest_gap(&frames) >= 33.0, "{frames:?}");
    }

    #[test]
    fn admits_every_frame_at_or_below_the_output_fps() {
        // 30 FPS con hasta 3 ms de jitter y 20 FPS (minimizado).
        let jitter = [3.0, -3.0, 2.0, -2.0, 1.0, -1.0, 3.0, 0.0];
        let arrivals = every(30.0, 10.0, 0.0)
            .into_iter()
            .zip(jitter.iter().cycle())
            .map(|(ms, jitter)| ms + jitter)
            .collect::<Vec<_>>();
        assert_eq!(admitted(arrivals).len(), 300);
        assert_eq!(admitted(every(20.0, 10.0, 0.0)).len(), 200);
    }

    #[test]
    fn reads_shared_memory_in_any_byte_order_and_fits_the_whole_canvas() {
        let mut scratch = (Vec::new(), Vec::new(), RgbaResizer::default());
        let mut output = vec![9; 4 * 4];
        // Dos píxeles BGRA con una fila de relleno de 4 bytes y 2 de offset.
        let mapped = [0, 0, 10, 20, 30, 40, 50, 60, 70, 80, 0, 0, 0, 0];
        read_shared(
            &mapped,
            2,
            12,
            negotiated(ss::SPA_VIDEO_FORMAT_BGRA, 2, 1),
            (&mut scratch.0, &mut scratch.1, &mut scratch.2),
            (4, 1),
            &mut output,
        )
        .unwrap();
        // Lienzo 2×1 centrado en 4×1: márgenes transparentes a los lados.
        assert_eq!(
            output,
            [0, 0, 0, 0, 30, 20, 10, 40, 70, 60, 50, 80, 0, 0, 0, 0]
        );
        read_shared(
            &mapped[2..10],
            0,
            0,
            negotiated(ss::SPA_VIDEO_FORMAT_ARGB, 2, 1),
            (&mut scratch.0, &mut scratch.1, &mut scratch.2),
            (2, 1),
            &mut output[..8],
        )
        .unwrap();
        assert_eq!(&output[..8], [20, 30, 40, 10, 60, 70, 80, 50]);
        assert!(
            read_shared(
                &mapped[..6],
                2,
                0,
                negotiated(ss::SPA_VIDEO_FORMAT_RGBA, 2, 1),
                (&mut scratch.0, &mut scratch.1, &mut scratch.2),
                (2, 1),
                &mut output[..8],
            )
            .is_err()
        );
    }

    #[test]
    fn opacity_is_measured_inside_the_fitted_canvas() {
        // Lienzo 2×1 en 4×1: los márgenes transparentes no cuentan.
        let opaque = [0, 0, 0, 0, 1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0];
        assert!(is_opaque(&opaque, (2, 1), (4, 1)));
        let mut transparent = opaque;
        transparent[7] = 128;
        assert!(!is_opaque(&transparent, (2, 1), (4, 1)));
    }

    fn node(id: u32, serial: u64, client: u32) -> (u32, GraphNode) {
        (
            id,
            GraphNode {
                serial,
                client: Some(client),
                global: GlobalObject {
                    id,
                    permissions: pw::permissions::PermissionFlags::empty(),
                    type_: ObjectType::Node,
                    version: 3,
                    props: None,
                },
            },
        )
    }

    #[test]
    fn targets_the_node_of_the_newest_instance() {
        let directory = TempDirectory::new();
        let config = VeadotubeConfig {
            node_prefix: "veadotube".into(),
            instances_directory: Some(directory.0.clone()),
        };
        let mut graph = Graph::default();
        graph.nodes.extend([node(40, 400, 7), node(50, 500, 8)]);
        graph.clients.extend([(7, 1000), (8, 2000)]);
        // Sin archivos de instancia: el nodo más reciente.
        assert_eq!(choose_target(&graph, &config), Ok(50));
        directory.write_instance(0x10, 1000);
        assert_eq!(choose_target(&graph, &config), Ok(40));
        // La instancia más reciente manda aunque su nodo sea más antiguo.
        directory.write_instance(0x20, 2000);
        assert_eq!(choose_target(&graph, &config), Ok(50));
        // La más reciente no publica video: no se usa la anterior.
        directory.write_instance(0x30, 3000);
        assert_eq!(
            choose_target(&graph, &config),
            Err(VeadotubeState::NoPipeWireOutput)
        );
        let empty = Graph::default();
        let no_files = VeadotubeConfig {
            instances_directory: None,
            ..config
        };
        assert_eq!(
            choose_target(&empty, &no_files),
            Err(VeadotubeState::NotFound)
        );
    }

    /// Emisor de video por memoria compartida que marca su ritmo, como
    /// libfunnel en modo asíncrono: color premultiplicado BGRA uniforme.
    pub(crate) struct Producer {
        quit: pw::channel::Sender<()>,
        thread: Option<JoinHandle<()>>,
    }

    impl Producer {
        pub(crate) fn start(name: String, size: (u32, u32), bgra: [u8; 4]) -> Self {
            let (quit, quit_rx) = pw::channel::channel::<()>();
            let (ready_tx, ready_rx) = mpsc::channel();
            let thread = thread::spawn(move || {
                pw::init();
                let mainloop = pw::main_loop::MainLoopRc::new(None).unwrap();
                let context = pw::context::ContextRc::new(&mainloop, None).unwrap();
                let core = context.connect_rc(None).unwrap();
                let stream = pw::stream::StreamRc::new(
                    core,
                    &name,
                    properties! {
                        *pw::keys::MEDIA_TYPE => "Video",
                        *pw::keys::MEDIA_CLASS => "Stream/Output/Video",
                        *pw::keys::NODE_NAME => name.as_str(),
                    },
                )
                .unwrap();
                let (width, height) = size;
                let listener = stream
                    .add_local_listener_with_user_data(())
                    .param_changed(move |stream, _, id, param| {
                        if id != ss::SPA_PARAM_Format || param.is_none() {
                            return;
                        }
                        let buffers = serialize(Value::Object(Object {
                            type_: SpaTypes::ObjectParamBuffers.as_raw(),
                            id: ss::SPA_PARAM_Buffers,
                            properties: vec![
                                Property::new(ss::SPA_PARAM_BUFFERS_buffers, Value::Int(4)),
                                Property::new(ss::SPA_PARAM_BUFFERS_blocks, Value::Int(1)),
                                Property::new(
                                    ss::SPA_PARAM_BUFFERS_size,
                                    Value::Int((width * height * 4) as i32),
                                ),
                                Property::new(
                                    ss::SPA_PARAM_BUFFERS_stride,
                                    Value::Int((width * 4) as i32),
                                ),
                                Property::new(
                                    ss::SPA_PARAM_BUFFERS_dataType,
                                    Value::Int(1 << ss::SPA_DATA_MemFd),
                                ),
                            ],
                        }));
                        let mut pods = [Pod::from_bytes(&buffers).unwrap()];
                        stream.update_params(&mut pods).unwrap();
                    })
                    .process(move |stream, _| {
                        let Some(mut buffer) = stream.dequeue_buffer() else {
                            return;
                        };
                        let data = &mut buffer.datas_mut()[0];
                        if let Some(pixels) = data.data() {
                            for pixel in pixels.chunks_exact_mut(4) {
                                pixel.copy_from_slice(&bgra);
                            }
                        }
                        let chunk = data.chunk_mut();
                        *chunk.offset_mut() = 0;
                        *chunk.stride_mut() = (width * 4) as i32;
                        *chunk.size_mut() = width * height * 4;
                    })
                    .register()
                    .unwrap();
                let format = serialize(Value::Object(Object {
                    type_: SpaTypes::ObjectParamFormat.as_raw(),
                    id: ss::SPA_PARAM_EnumFormat,
                    properties: vec![
                        Property::new(
                            ss::SPA_FORMAT_mediaType,
                            Value::Id(Id(ss::SPA_MEDIA_TYPE_video)),
                        ),
                        Property::new(
                            ss::SPA_FORMAT_mediaSubtype,
                            Value::Id(Id(ss::SPA_MEDIA_SUBTYPE_raw)),
                        ),
                        Property::new(
                            ss::SPA_FORMAT_VIDEO_format,
                            Value::Id(Id(ss::SPA_VIDEO_FORMAT_BGRA)),
                        ),
                        Property::new(
                            ss::SPA_FORMAT_VIDEO_size,
                            Value::Rectangle(Rectangle { width, height }),
                        ),
                        Property::new(
                            ss::SPA_FORMAT_VIDEO_framerate,
                            Value::Fraction(Fraction { num: 0, denom: 1 }),
                        ),
                    ],
                }));
                let mut pods = [Pod::from_bytes(&format).unwrap()];
                stream
                    .connect(
                        spa::utils::Direction::Output,
                        None,
                        pw::stream::StreamFlags::DRIVER | pw::stream::StreamFlags::MAP_BUFFERS,
                        &mut pods,
                    )
                    .unwrap();
                // El emisor marca el ritmo: 30 FPS.
                let tick_stream = stream.clone();
                let timer = mainloop.loop_().add_timer(move |_| {
                    // Falla mientras el stream aún no conduce el grafo.
                    let _ = tick_stream.trigger_process();
                });
                timer
                    .update_timer(
                        Some(Duration::from_millis(1)),
                        Some(Duration::from_millis(33)),
                    )
                    .into_result()
                    .unwrap();
                let quit_loop = mainloop.clone();
                let _quit = quit_rx.attach(mainloop.loop_(), move |()| quit_loop.quit());
                ready_tx.send(()).unwrap();
                mainloop.run();
                drop(timer);
                let _ = stream.disconnect();
                drop(listener);
            });
            ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            Self {
                quit,
                thread: Some(thread),
            }
        }
    }

    impl Drop for Producer {
        fn drop(&mut self) {
            let _ = self.quit.send(());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn wait_for(source: &mut VeadotubeSource, wanted: fn(&VeadotubePoll) -> bool) -> VeadotubePoll {
        let started = Instant::now();
        loop {
            let poll = source.poll(None);
            if wanted(&poll) {
                return poll;
            }
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "estado: {:?}",
                source.report().state
            );
        }
    }

    #[test]
    #[ignore = "requiere PipeWire; crea nodos de video temporales"]
    fn receives_a_shared_memory_producer_and_survives_its_restart() {
        let directory = TempDirectory::new();
        directory.write_instance(0x10, std::process::id());
        let name = format!("maski-test-veadotube-{}", std::process::id());
        // Rojo y verde premultiplicados con alfa 128, en BGRA.
        let producer = Producer::start(name.clone(), (32, 18), [0, 64, 128, 128]);
        let mut source = VeadotubeSource::start(
            VeadotubeConfig {
                node_prefix: name.clone(),
                instances_directory: Some(directory.0.clone()),
            },
            (64, 36),
            30,
            None,
        );
        let VeadotubePoll::Frame(frame) =
            wait_for(&mut source, |poll| matches!(poll, VeadotubePoll::Frame(_)))
        else {
            unreachable!()
        };
        // 32×18 encaja exactamente en 64×36: el color llega sin márgenes.
        assert_eq!(&frame[..4], [128, 64, 0, 128]);
        let center = (18 * 64 + 32) * 4;
        assert_eq!(&frame[center..center + 4], [128, 64, 0, 128]);
        thread::sleep(Duration::from_millis(500));
        // Al pausar se descartan los frames en cola.
        source.drain();
        let report = source.report();
        assert_eq!(report.state, VeadotubeState::Streaming);
        assert!(!report.opaque);
        assert!(report.fps > 15.0, "{} FPS", report.fps);

        // veadotube se cierra: tras 1 s, sin señal; el nodo deja de existir.
        drop(producer);
        // El archivo de instancia caduca a los 10 s: se renueva como haría
        // veadotube mientras sigue abierto.
        directory.write_instance(0x10, std::process::id());
        let lost = Instant::now();
        wait_for(&mut source, |poll| matches!(poll, VeadotubePoll::NoSignal));
        assert!(lost.elapsed() >= NO_SIGNAL_AFTER - Duration::from_millis(100));
        thread::sleep(Duration::from_millis(600));
        assert_eq!(source.report().state, VeadotubeState::NoPipeWireOutput);
        // Después borra su archivo de instancia: ya no está abierto.
        for entry in fs::read_dir(&directory.0).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        thread::sleep(Duration::from_millis(600));
        assert_eq!(source.report().state, VeadotubeState::NotFound);

        // Vuelve a abrirse: la fuente se reconecta sola.
        directory.write_instance(0x10, std::process::id());
        let _producer = Producer::start(name, (32, 18), [0, 0, 255, 255]);
        let VeadotubePoll::Frame(frame) =
            wait_for(&mut source, |poll| matches!(poll, VeadotubePoll::Frame(_)))
        else {
            unreachable!()
        };
        assert_eq!(&frame[..4], [255, 0, 0, 255]);
        thread::sleep(Duration::from_millis(800));
        let report = source.report();
        assert!(report.opaque);
        // Los FPS se miden desde que volvió la señal, no desde el informe
        // anterior.
        assert!(report.fps > 15.0, "{} FPS", report.fps);
    }

    #[test]
    #[ignore = "requiere veadotube abierto con su servidor PipeWire y la GPU"]
    fn receives_a_running_veadotube_through_the_gpu() {
        // MASKI_VEADOTUBE_INSTANCES apunta a la carpeta de una instancia
        // aislada (HOME=/tmp/... veadotube-mini) para no usar la del usuario.
        let instances_directory = std::env::var_os("MASKI_VEADOTUBE_INSTANCES")
            .map(PathBuf::from)
            .or_else(veadotube::instances_directory);
        let mut source = VeadotubeSource::start(
            VeadotubeConfig {
                instances_directory,
                ..VeadotubeConfig::default()
            },
            (1280, 720),
            30,
            None,
        );
        let VeadotubePoll::Frame(frame) =
            wait_for(&mut source, |poll| matches!(poll, VeadotubePoll::Frame(_)))
        else {
            unreachable!()
        };
        // MASKI_VEADOTUBE_DUMP guarda el frame (premultiplicado) para verlo.
        if let Some(path) = std::env::var_os("MASKI_VEADOTUBE_DUMP") {
            image::RgbaImage::from_raw(1280, 720, frame.to_vec())
                .unwrap()
                .save(path)
                .unwrap();
        }
        // Alfa premultiplicado: ningún canal supera su alfa.
        assert!(
            frame
                .chunks_exact(4)
                .all(|pixel| pixel[..3].iter().all(|value| *value <= pixel[3]))
        );
        source.report();
        let started = Instant::now();
        let mut frames = 0;
        while started.elapsed() < Duration::from_secs(5) {
            if let VeadotubePoll::Frame(_) = source.poll(None) {
                frames += 1;
            }
        }
        let report = source.report();
        eprintln!(
            "veadotube: {:?}, {:.1} FPS recibidos, {:.1} FPS entregados, opaco {}",
            report.state,
            report.fps,
            frames as f64 / started.elapsed().as_secs_f64(),
            report.opaque
        );
        assert_eq!(report.state, VeadotubeState::Streaming);
        assert!(report.fps > 25.0);
    }
}
