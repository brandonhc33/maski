//! Importación de DMA-BUF por EGL/GLES y lectura a RAM.
//!
//! veadotube sólo entrega DMA-BUF en el diseño de la GPU (en NVIDIA,
//! *block-linear* comprimido): no se puede leer con `mmap`. Se importa cada
//! buffer como `EGLImage` en una pantalla EGL de plataforma dispositivo, sin
//! ventana ni superficie, se encaja en la GPU al tamaño de salida y se lee
//! con `glReadPixels`.
//!
//! libEGL y libGLESv2 se cargan con `dlopen` al crear el importador: Maski
//! arranca aunque falten y sólo la fuente veadotube las necesita. El contexto
//! queda activo en el hilo que crea el importador, que no es `Send`.

use libloading::Library;
use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_void},
    os::fd::{AsRawFd, BorrowedFd},
    path::{Path, PathBuf},
    ptr,
};

pub const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// Formatos DRM de 32 bits con alfa. El nombre indica el orden de los
/// componentes en un entero little-endian: `ARGB8888` son bytes B, G, R, A.
pub const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
pub const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
pub const DRM_FORMAT_BGRA8888: u32 = u32::from_le_bytes(*b"BA24");
pub const DRM_FORMAT_RGBA8888: u32 = u32::from_le_bytes(*b"RA24");

type EglDisplay = *mut c_void;
type EglContext = *mut c_void;
type EglConfig = *mut c_void;
type EglImage = *mut c_void;
type EglDevice = *mut c_void;
type EglInt = i32;
type EglBoolean = u32;

const EGL_NONE: EglInt = 0x3038;
const EGL_EXTENSIONS: EglInt = 0x3055;
const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
const EGL_OPENGL_ES3_BIT: EglInt = 0x0040;
const EGL_SURFACE_TYPE: EglInt = 0x3033;
const EGL_PLATFORM_DEVICE_EXT: u32 = 0x313f;
const EGL_DRM_RENDER_NODE_FILE_EXT: EglInt = 0x3377;
const EGL_OPENGL_ES_API: u32 = 0x30a0;
const EGL_CONTEXT_MAJOR_VERSION: EglInt = 0x3098;
const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_WIDTH: EglInt = 0x3057;
const EGL_HEIGHT: EglInt = 0x3056;
const EGL_LINUX_DRM_FOURCC_EXT: EglInt = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EglInt = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EglInt = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EglInt = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EglInt = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EglInt = 0x3444;

const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_FRAMEBUFFER: u32 = 0x8d40;
const GL_READ_FRAMEBUFFER: u32 = 0x8ca8;
const GL_DRAW_FRAMEBUFFER: u32 = 0x8ca9;
const GL_RENDERBUFFER: u32 = 0x8d41;
const GL_COLOR_ATTACHMENT0: u32 = 0x8ce0;
const GL_FRAMEBUFFER_COMPLETE: u32 = 0x8cd5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_RGBA: u32 = 0x1908;
const GL_RGBA8: u32 = 0x8058;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_PACK_ALIGNMENT: u32 = 0x0d05;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_LINEAR: u32 = 0x2601;
const GL_RENDERER: u32 = 0x1f01;

/// Un plano de un DMA-BUF tal como lo describe PipeWire.
pub struct DmaBufFrame<'a> {
    pub fd: BorrowedFd<'a>,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
}

/// Rectángulo `(x, y, ancho, alto)` del lienzo completo encajado y centrado
/// en el destino, conservando la proporción.
pub fn contain_rect(source: (u32, u32), target: (u32, u32)) -> (u32, u32, u32, u32) {
    if source.0 == 0 || source.1 == 0 {
        return (0, 0, 0, 0);
    }
    let scale = (target.0 as f64 / source.0 as f64).min(target.1 as f64 / source.1 as f64);
    let width = ((source.0 as f64 * scale).round() as u32).clamp(1, target.0);
    let height = ((source.1 as f64 * scale).round() as u32).clamp(1, target.1);
    (
        (target.0 - width) / 2,
        (target.1 - height) / 2,
        width,
        height,
    )
}

macro_rules! functions {
    ($name:ident { $($field:ident: fn($($argument:ty),*) $(-> $result:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name {
            $($field: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl $name {
            /// SAFETY: los tipos declarados deben coincidir con los de la
            /// biblioteca para cada símbolo.
            unsafe fn load(library: &Library) -> Result<Self, String> {
                Ok(Self {
                    $($field: unsafe {
                        *library
                            .get::<unsafe extern "C" fn($($argument),*) $(-> $result)?>(
                                concat!(stringify!($field), "\0").as_bytes(),
                            )
                            .map_err(|error| format!("falta {}: {error}", stringify!($field)))?
                    },)*
                })
            }
        }
    };
}

functions!(Egl {
    eglGetProcAddress: fn(*const c_char) -> *mut c_void;
    eglQueryString: fn(EglDisplay, EglInt) -> *const c_char;
    eglInitialize: fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBoolean;
    eglTerminate: fn(EglDisplay) -> EglBoolean;
    eglBindAPI: fn(u32) -> EglBoolean;
    eglChooseConfig: fn(EglDisplay, *const EglInt, *mut EglConfig, EglInt, *mut EglInt) -> EglBoolean;
    eglCreateContext: fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
    eglDestroyContext: fn(EglDisplay, EglContext) -> EglBoolean;
    eglMakeCurrent: fn(EglDisplay, *mut c_void, *mut c_void, EglContext) -> EglBoolean;
    eglGetError: fn() -> EglInt;
});

functions!(Gles {
    glGenTextures: fn(i32, *mut u32);
    glDeleteTextures: fn(i32, *const u32);
    glBindTexture: fn(u32, u32);
    glTexParameteri: fn(u32, u32, i32);
    glGenFramebuffers: fn(i32, *mut u32);
    glDeleteFramebuffers: fn(i32, *const u32);
    glBindFramebuffer: fn(u32, u32);
    glFramebufferTexture2D: fn(u32, u32, u32, u32, i32);
    glFramebufferRenderbuffer: fn(u32, u32, u32, u32);
    glGenRenderbuffers: fn(i32, *mut u32);
    glDeleteRenderbuffers: fn(i32, *const u32);
    glBindRenderbuffer: fn(u32, u32);
    glRenderbufferStorage: fn(u32, u32, i32, i32);
    glCheckFramebufferStatus: fn(u32) -> u32;
    glClearColor: fn(f32, f32, f32, f32);
    glClear: fn(u32);
    glBlitFramebuffer: fn(i32, i32, i32, i32, i32, i32, i32, i32, u32, u32);
    glPixelStorei: fn(u32, i32);
    glReadPixels: fn(i32, i32, i32, i32, u32, u32, *mut c_void);
    glGetError: fn() -> u32;
    glGetString: fn(u32) -> *const u8;
});

type QueryDevices = unsafe extern "C" fn(EglInt, *mut EglDevice, *mut EglInt) -> EglBoolean;
type QueryDeviceString = unsafe extern "C" fn(EglDevice, EglInt) -> *const c_char;
type GetPlatformDisplay = unsafe extern "C" fn(u32, *mut c_void, *const EglInt) -> EglDisplay;
type QueryModifiers = unsafe extern "C" fn(
    EglDisplay,
    EglInt,
    EglInt,
    *mut u64,
    *mut EglBoolean,
    *mut EglInt,
) -> EglBoolean;
type CreateImage =
    unsafe extern "C" fn(EglDisplay, EglContext, u32, *mut c_void, *const EglInt) -> EglImage;
type DestroyImage = unsafe extern "C" fn(EglDisplay, EglImage) -> EglBoolean;
type ImageTargetTexture = unsafe extern "C" fn(u32, EglImage);

struct Imported {
    image: EglImage,
    texture: u32,
    framebuffer: u32,
    width: u32,
    height: u32,
}

/// Destino del encaje: un renderbuffer RGBA del tamaño de salida.
struct Target {
    framebuffer: u32,
    renderbuffer: u32,
    width: u32,
    height: u32,
}

pub struct GpuImporter {
    egl: Egl,
    gl: Gles,
    query_modifiers: QueryModifiers,
    create_image: CreateImage,
    destroy_image: DestroyImage,
    image_target: ImageTargetTexture,
    display: EglDisplay,
    context: EglContext,
    render_node: PathBuf,
    renderer: String,
    images: HashMap<u64, Imported>,
    target: Option<Target>,
    // Las bibliotecas se descargan al final, después de liberar todo lo demás.
    _gles_library: Library,
    _egl_library: Library,
}

impl GpuImporter {
    /// Crea la pantalla y el contexto GLES 3 en el primer dispositivo EGL con
    /// nodo render (o en `preferred_render_node` si existe) y lo deja activo en
    /// este hilo.
    pub fn new(preferred_render_node: Option<&Path>) -> Result<Self, String> {
        // SAFETY: bibliotecas del sistema estándar (libglvnd o Mesa).
        let egl_library = unsafe { Library::new("libEGL.so.1") }
            .map_err(|error| format!("No se pudo cargar libEGL: {error}"))?;
        let gles_library = unsafe { Library::new("libGLESv2.so.2") }
            .map_err(|error| format!("No se pudo cargar libGLESv2: {error}"))?;
        // SAFETY: los tipos coinciden con las firmas de EGL 1.5 y GLES 3.
        let egl = unsafe { Egl::load(&egl_library)? };
        let gl = unsafe { Gles::load(&gles_library)? };
        let proc = |name: &CStr| {
            // SAFETY: nombre terminado en NUL; devuelve null si no existe.
            let pointer = unsafe { (egl.eglGetProcAddress)(name.as_ptr()) };
            if pointer.is_null() {
                Err(format!("EGL no ofrece {}", name.to_string_lossy()))
            } else {
                Ok(pointer)
            }
        };
        // SAFETY: cada puntero se convierte a la firma de su extensión.
        let (query_devices, query_device_string, get_display): (
            QueryDevices,
            QueryDeviceString,
            GetPlatformDisplay,
        ) = unsafe {
            (
                std::mem::transmute::<*mut c_void, QueryDevices>(proc(c"eglQueryDevicesEXT")?),
                std::mem::transmute::<*mut c_void, QueryDeviceString>(proc(
                    c"eglQueryDeviceStringEXT",
                )?),
                std::mem::transmute::<*mut c_void, GetPlatformDisplay>(proc(
                    c"eglGetPlatformDisplayEXT",
                )?),
            )
        };
        let mut devices = [ptr::null_mut(); 16];
        let mut count = 0;
        // SAFETY: el arreglo admite 16 dispositivos y `count` es válido.
        unsafe { query_devices(devices.len() as EglInt, devices.as_mut_ptr(), &mut count) };
        let candidates = devices[..count.clamp(0, 16) as usize]
            .iter()
            .filter_map(|device| {
                // SAFETY: dispositivo devuelto por eglQueryDevicesEXT.
                let node = unsafe { query_device_string(*device, EGL_DRM_RENDER_NODE_FILE_EXT) };
                (!node.is_null()).then(|| {
                    // SAFETY: cadena de EGL terminada en NUL.
                    let node = unsafe { CStr::from_ptr(node) };
                    (*device, PathBuf::from(node.to_string_lossy().into_owned()))
                })
            })
            .collect::<Vec<_>>();
        let (device, render_node) = candidates
            .iter()
            .find(|(_, node)| Some(node.as_path()) == preferred_render_node)
            .or_else(|| candidates.first())
            .cloned()
            .ok_or("Ningún dispositivo EGL tiene nodo render DRM")?;
        // SAFETY: dispositivo válido de la plataforma EGL_EXT_platform_device.
        let display = unsafe { get_display(EGL_PLATFORM_DEVICE_EXT, device, ptr::null()) };
        if display.is_null() {
            return Err("eglGetPlatformDisplayEXT no devolvió pantalla".into());
        }
        let (mut major, mut minor) = (0, 0);
        // SAFETY: pantalla recién obtenida.
        if unsafe { (egl.eglInitialize)(display, &mut major, &mut minor) } == 0 {
            // SAFETY: función sin argumentos.
            return Err(format!("eglInitialize: {:#x}", unsafe {
                (egl.eglGetError)()
            }));
        }
        // A partir de aquí, un error termina la pantalla.
        let fail = |message: String| {
            // SAFETY: pantalla inicializada arriba y sin contexto activo.
            unsafe { (egl.eglTerminate)(display) };
            message
        };
        // SAFETY: pantalla inicializada; la cadena vive mientras la pantalla.
        let extensions = unsafe { (egl.eglQueryString)(display, EGL_EXTENSIONS) };
        let extensions = if extensions.is_null() {
            String::new()
        } else {
            // SAFETY: cadena de EGL terminada en NUL.
            unsafe { CStr::from_ptr(extensions) }
                .to_string_lossy()
                .into_owned()
        };
        let has = |name: &str| extensions.split_whitespace().any(|value| value == name);
        for required in [
            "EGL_EXT_image_dma_buf_import",
            "EGL_EXT_image_dma_buf_import_modifiers",
            "EGL_KHR_surfaceless_context",
        ] {
            if !has(required) {
                return Err(fail(format!("La pantalla EGL no ofrece {required}")));
            }
        }
        // SAFETY: API válida de EGL.
        unsafe { (egl.eglBindAPI)(EGL_OPENGL_ES_API) };
        let mut config = ptr::null_mut();
        if !has("EGL_KHR_no_config_context") {
            let attributes = [
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_SURFACE_TYPE,
                0,
                EGL_NONE,
            ];
            let mut found = 0;
            // SAFETY: atributos terminados en EGL_NONE; espacio para una config.
            let chosen = unsafe {
                (egl.eglChooseConfig)(display, attributes.as_ptr(), &mut config, 1, &mut found)
            };
            if chosen == 0 || found == 0 {
                return Err(fail("Sin configuración EGL para GLES 3".into()));
            }
        }
        let attributes = [EGL_CONTEXT_MAJOR_VERSION, 3, EGL_NONE];
        // SAFETY: pantalla inicializada y atributos terminados en EGL_NONE.
        let context = unsafe {
            (egl.eglCreateContext)(display, config, ptr::null_mut(), attributes.as_ptr())
        };
        if context.is_null() {
            // SAFETY: función sin argumentos.
            let code = unsafe { (egl.eglGetError)() };
            return Err(fail(format!("eglCreateContext: {code:#x}")));
        }
        // SAFETY: contexto sin superficie (EGL_KHR_surfaceless_context).
        if unsafe { (egl.eglMakeCurrent)(display, ptr::null_mut(), ptr::null_mut(), context) } == 0
        {
            // SAFETY: función sin argumentos; contexto creado arriba.
            let code = unsafe { (egl.eglGetError)() };
            unsafe { (egl.eglDestroyContext)(display, context) };
            return Err(fail(format!("eglMakeCurrent: {code:#x}")));
        }
        // SAFETY: cada puntero se convierte a la firma de su extensión.
        let extension_functions = unsafe {
            (|| -> Result<_, String> {
                Ok((
                    std::mem::transmute::<*mut c_void, QueryModifiers>(proc(
                        c"eglQueryDmaBufModifiersEXT",
                    )?),
                    std::mem::transmute::<*mut c_void, CreateImage>(proc(c"eglCreateImageKHR")?),
                    std::mem::transmute::<*mut c_void, DestroyImage>(proc(c"eglDestroyImageKHR")?),
                    std::mem::transmute::<*mut c_void, ImageTargetTexture>(proc(
                        c"glEGLImageTargetTexture2DOES",
                    )?),
                ))
            })()
        };
        let (query_modifiers, create_image, destroy_image, image_target) = match extension_functions
        {
            Ok(functions) => functions,
            Err(error) => {
                // SAFETY: contexto activo creado arriba.
                unsafe {
                    (egl.eglMakeCurrent)(
                        display,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    );
                    (egl.eglDestroyContext)(display, context);
                }
                return Err(fail(error));
            }
        };
        // SAFETY: contexto activo; la cadena es de GL y termina en NUL.
        let renderer = unsafe {
            let value = (gl.glGetString)(GL_RENDERER);
            if value.is_null() {
                String::new()
            } else {
                CStr::from_ptr(value.cast()).to_string_lossy().into_owned()
            }
        };
        Ok(Self {
            egl,
            gl,
            query_modifiers,
            create_image,
            destroy_image,
            image_target,
            display,
            context,
            render_node,
            renderer,
            images: HashMap::new(),
            target: None,
            _gles_library: gles_library,
            _egl_library: egl_library,
        })
    }

    /// Nodo DRM del dispositivo elegido, para los syncobj de sus buffers.
    pub fn render_node(&self) -> &Path {
        &self.render_node
    }

    pub fn renderer(&self) -> &str {
        &self.renderer
    }

    /// Modificadores que EGL importa como `GL_TEXTURE_2D` para el formato.
    /// Se omiten los *external only*: no admiten un FBO para leerlos.
    pub fn modifiers(&self, fourcc: u32) -> Vec<u64> {
        let mut count = 0;
        // SAFETY: la primera llamada sólo cuenta los modificadores.
        unsafe {
            (self.query_modifiers)(
                self.display,
                fourcc as EglInt,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut count,
            )
        };
        let mut modifiers = vec![0_u64; count.max(0) as usize];
        let mut external = vec![0_u32; modifiers.len()];
        // SAFETY: ambos arreglos tienen `count` elementos.
        unsafe {
            (self.query_modifiers)(
                self.display,
                fourcc as EglInt,
                modifiers.len() as EglInt,
                modifiers.as_mut_ptr(),
                external.as_mut_ptr(),
                &mut count,
            )
        };
        modifiers
            .into_iter()
            .zip(external)
            .take(count.max(0) as usize)
            .filter_map(|(modifier, external)| (external == 0).then_some(modifier))
            .collect()
    }

    pub fn is_imported(&self, key: u64) -> bool {
        self.images.contains_key(&key)
    }

    /// Importa un buffer una vez; después basta con su clave. EGL duplica el
    /// descriptor, así que el original puede cerrarse.
    pub fn import(&mut self, key: u64, frame: &DmaBufFrame<'_>) -> Result<(), String> {
        self.forget(key);
        let mut attributes = vec![
            EGL_WIDTH,
            frame.width as EglInt,
            EGL_HEIGHT,
            frame.height as EglInt,
            EGL_LINUX_DRM_FOURCC_EXT,
            frame.fourcc as EglInt,
            EGL_DMA_BUF_PLANE0_FD_EXT,
            frame.fd.as_raw_fd(),
            EGL_DMA_BUF_PLANE0_OFFSET_EXT,
            frame.offset as EglInt,
            EGL_DMA_BUF_PLANE0_PITCH_EXT,
            frame.stride as EglInt,
        ];
        if frame.modifier != DRM_FORMAT_MOD_INVALID {
            attributes.extend([
                EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                frame.modifier as u32 as EglInt,
                EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                (frame.modifier >> 32) as u32 as EglInt,
            ]);
        }
        attributes.push(EGL_NONE);
        // SAFETY: atributos terminados en EGL_NONE; el descriptor sigue
        // abierto durante la llamada.
        let image = unsafe {
            (self.create_image)(
                self.display,
                ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                ptr::null_mut(),
                attributes.as_ptr(),
            )
        };
        if image.is_null() {
            // SAFETY: función sin argumentos.
            return Err(format!("eglCreateImageKHR: {:#x}", unsafe {
                (self.egl.eglGetError)()
            }));
        }
        let (mut texture, mut framebuffer) = (0, 0);
        // SAFETY: contexto activo en este hilo; la imagen es válida.
        let status = unsafe {
            (self.gl.glGenTextures)(1, &mut texture);
            (self.gl.glBindTexture)(GL_TEXTURE_2D, texture);
            (self.gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR as i32);
            (self.gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR as i32);
            (self.image_target)(GL_TEXTURE_2D, image);
            (self.gl.glGenFramebuffers)(1, &mut framebuffer);
            (self.gl.glBindFramebuffer)(GL_FRAMEBUFFER, framebuffer);
            (self.gl.glFramebufferTexture2D)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                texture,
                0,
            );
            (self.gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER)
        };
        let imported = Imported {
            image,
            texture,
            framebuffer,
            width: frame.width,
            height: frame.height,
        };
        // SAFETY: función sin argumentos con contexto activo.
        let error = unsafe { (self.gl.glGetError)() };
        if status != GL_FRAMEBUFFER_COMPLETE || error != 0 {
            self.release(imported);
            return Err(format!(
                "El buffer importado no admite lectura (FBO {status:#x}, glError {error:#x})"
            ));
        }
        self.images.insert(key, imported);
        Ok(())
    }

    /// Encaja el buffer completo y centrado en `size`, sobre transparente, y
    /// lo lee en `output` como RGBA con la fila superior primero. El filtro
    /// lineal es correcto para el alfa premultiplicado.
    pub fn read_fitted(
        &mut self,
        key: u64,
        size: (u32, u32),
        output: &mut [u8],
    ) -> Result<(), String> {
        if output.len() != size.0 as usize * size.1 as usize * 4 {
            return Err("El destino no tiene el tamaño de salida".into());
        }
        let Some(image) = self.images.get(&key) else {
            return Err("Buffer no importado".into());
        };
        let (source_width, source_height, source_framebuffer) =
            (image.width, image.height, image.framebuffer);
        let target = self.target(size)?;
        let (x, y, width, height) = contain_rect((source_width, source_height), size);
        // SAFETY: contexto activo; los FBO y el destino son válidos y
        // `output` tiene ancho × alto × 4 bytes con alineación 1.
        unsafe {
            (self.gl.glBindFramebuffer)(GL_DRAW_FRAMEBUFFER, target);
            (self.gl.glClearColor)(0.0, 0.0, 0.0, 0.0);
            (self.gl.glClear)(GL_COLOR_BUFFER_BIT);
            (self.gl.glBindFramebuffer)(GL_READ_FRAMEBUFFER, source_framebuffer);
            (self.gl.glBlitFramebuffer)(
                0,
                0,
                source_width as i32,
                source_height as i32,
                x as i32,
                y as i32,
                (x + width) as i32,
                (y + height) as i32,
                GL_COLOR_BUFFER_BIT,
                GL_LINEAR,
            );
            (self.gl.glBindFramebuffer)(GL_READ_FRAMEBUFFER, target);
            (self.gl.glPixelStorei)(GL_PACK_ALIGNMENT, 1);
            (self.gl.glReadPixels)(
                0,
                0,
                size.0 as i32,
                size.1 as i32,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                output.as_mut_ptr().cast(),
            );
            match (self.gl.glGetError)() {
                0 => Ok(()),
                error => Err(format!("Lectura GL fallida: {error:#x}")),
            }
        }
    }

    /// Suelta la imagen de un buffer que PipeWire retiró.
    pub fn forget(&mut self, key: u64) {
        if let Some(imported) = self.images.remove(&key) {
            self.release(imported);
        }
    }

    /// Suelta todas las imágenes, p. ej. al renegociar el formato.
    pub fn forget_all(&mut self) {
        for (_, imported) in std::mem::take(&mut self.images) {
            self.release(imported);
        }
    }

    fn release(&self, imported: Imported) {
        // SAFETY: objetos creados en este contexto, que sigue activo.
        unsafe {
            (self.gl.glDeleteFramebuffers)(1, &imported.framebuffer);
            (self.gl.glDeleteTextures)(1, &imported.texture);
            (self.destroy_image)(self.display, imported.image);
        }
    }

    fn target(&mut self, size: (u32, u32)) -> Result<u32, String> {
        if let Some(target) = &self.target
            && (target.width, target.height) == size
        {
            return Ok(target.framebuffer);
        }
        self.release_target();
        let (mut framebuffer, mut renderbuffer) = (0, 0);
        // SAFETY: contexto activo en este hilo.
        let status = unsafe {
            (self.gl.glGenRenderbuffers)(1, &mut renderbuffer);
            (self.gl.glBindRenderbuffer)(GL_RENDERBUFFER, renderbuffer);
            (self.gl.glRenderbufferStorage)(
                GL_RENDERBUFFER,
                GL_RGBA8,
                size.0 as i32,
                size.1 as i32,
            );
            (self.gl.glGenFramebuffers)(1, &mut framebuffer);
            (self.gl.glBindFramebuffer)(GL_FRAMEBUFFER, framebuffer);
            (self.gl.glFramebufferRenderbuffer)(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_RENDERBUFFER,
                renderbuffer,
            );
            (self.gl.glCheckFramebufferStatus)(GL_FRAMEBUFFER)
        };
        self.target = Some(Target {
            framebuffer,
            renderbuffer,
            width: size.0,
            height: size.1,
        });
        if status != GL_FRAMEBUFFER_COMPLETE {
            self.release_target();
            return Err(format!("Destino GL incompleto: {status:#x}"));
        }
        Ok(framebuffer)
    }

    fn release_target(&mut self) {
        if let Some(target) = self.target.take() {
            // SAFETY: objetos creados en este contexto, que sigue activo.
            unsafe {
                (self.gl.glDeleteFramebuffers)(1, &target.framebuffer);
                (self.gl.glDeleteRenderbuffers)(1, &target.renderbuffer);
            }
        }
    }
}

impl Drop for GpuImporter {
    fn drop(&mut self) {
        self.forget_all();
        self.release_target();
        // SAFETY: el contexto se desactiva antes de destruirlo; la pantalla es
        // propia de este importador (plataforma dispositivo).
        unsafe {
            (self.egl.eglMakeCurrent)(
                self.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            (self.egl.eglDestroyContext)(self.display, self.context);
            (self.egl.eglTerminate)(self.display);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};

    #[test]
    fn contains_the_whole_canvas_centered() {
        // La ventana maximizada de veadotube en la salida 720p.
        assert_eq!(contain_rect((1920, 1057), (1280, 720)), (0, 7, 1280, 705));
        assert_eq!(contain_rect((960, 540), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(contain_rect((1024, 1024), (1280, 720)), (280, 0, 720, 720));
        assert_eq!(contain_rect((0, 540), (1280, 720)), (0, 0, 0, 0));
    }

    #[test]
    fn drm_formats_keep_the_byte_order_of_their_names() {
        assert_eq!(DRM_FORMAT_ARGB8888, 0x3432_5241);
        assert_eq!(DRM_FORMAT_ABGR8888, 0x3432_4241);
    }

    const EGL_GL_TEXTURE_2D_KHR: u32 = 0x30b1;
    const GL_TEXTURE_2D_LEVEL: i32 = 0;

    type TexImage2D = unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    type TexSubImage2D =
        unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void);
    type ExportQuery =
        unsafe extern "C" fn(EglDisplay, EglImage, *mut i32, *mut i32, *mut u64) -> EglBoolean;
    type Export =
        unsafe extern "C" fn(EglDisplay, EglImage, *mut i32, *mut i32, *mut i32) -> EglBoolean;

    /// Exporta como DMA-BUF una textura GL con `pixels`, como haría otro
    /// proceso, para importarla por el mismo camino que veadotube.
    fn export_texture(
        importer: &GpuImporter,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Option<(OwnedFd, u32, u64, u32, u32)> {
        // SAFETY: firmas de GLES 3 y de EGL_MESA_image_dma_buf_export.
        unsafe {
            let tex_image = *importer
                ._gles_library
                .get::<TexImage2D>(b"glTexImage2D\0")
                .ok()?;
            let query = (importer.egl.eglGetProcAddress)(c"eglExportDMABUFImageQueryMESA".as_ptr());
            let export = (importer.egl.eglGetProcAddress)(c"eglExportDMABUFImageMESA".as_ptr());
            if query.is_null() || export.is_null() {
                return None;
            }
            let query: ExportQuery = std::mem::transmute::<*mut c_void, ExportQuery>(query);
            let export: Export = std::mem::transmute::<*mut c_void, Export>(export);
            let tex_sub_image = *importer
                ._gles_library
                .get::<TexSubImage2D>(b"glTexSubImage2D\0")
                .ok()?;
            let finish = *importer
                ._gles_library
                .get::<unsafe extern "C" fn()>(b"glFinish\0")
                .ok()?;
            let mut texture = 0;
            (importer.gl.glGenTextures)(1, &mut texture);
            (importer.gl.glBindTexture)(GL_TEXTURE_2D, texture);
            // Sin mipmaps, el filtro por defecto deja la textura incompleta.
            (importer.gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR as i32);
            tex_image(
                GL_TEXTURE_2D,
                GL_TEXTURE_2D_LEVEL,
                GL_RGBA8 as i32,
                width as i32,
                height as i32,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                ptr::null(),
            );
            let image = (importer.create_image)(
                importer.display,
                importer.context,
                EGL_GL_TEXTURE_2D_KHR,
                texture as usize as *mut c_void,
                [EGL_NONE].as_ptr(),
            );
            assert!(!image.is_null());
            let (mut fourcc, mut planes, mut modifier) = (0, 0, 0);
            assert_ne!(
                query(
                    importer.display,
                    image,
                    &mut fourcc,
                    &mut planes,
                    &mut modifier
                ),
                0
            );
            assert_eq!(planes, 1);
            let (mut fd, mut stride, mut offset) = (-1, 0, 0);
            assert_ne!(
                export(importer.display, image, &mut fd, &mut stride, &mut offset),
                0
            );
            // NVIDIA reasigna la memoria al crear la imagen exportable: los
            // píxeles se suben después y se espera a que terminen, como haría
            // el emisor antes de señalar su punto de adquisición.
            tex_sub_image(
                GL_TEXTURE_2D,
                GL_TEXTURE_2D_LEVEL,
                0,
                0,
                width as i32,
                height as i32,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.as_ptr().cast(),
            );
            finish();
            (importer.destroy_image)(importer.display, image);
            (importer.gl.glDeleteTextures)(1, &texture);
            Some((
                OwnedFd::from_raw_fd(fd),
                fourcc as u32,
                modifier,
                offset as u32,
                stride as u32,
            ))
        }
    }

    #[test]
    fn reads_an_imported_dmabuf_fitted_and_centered() {
        // Sin GPU con EGL de plataforma dispositivo (p. ej. en CI) no hay
        // nada que probar.
        let Ok(mut importer) = GpuImporter::new(None) else {
            return;
        };
        // 2×2 premultiplicado: rojo opaco, verde a medias, transparente, azul.
        let pixels = [255, 0, 0, 255, 0, 128, 0, 128, 0, 0, 0, 0, 0, 0, 255, 255];
        let Some((fd, fourcc, modifier, offset, stride)) = export_texture(&importer, 2, 2, &pixels)
        else {
            return;
        };
        let frame = DmaBufFrame {
            fd: fd.as_fd(),
            width: 2,
            height: 2,
            fourcc,
            modifier,
            offset,
            stride,
        };
        importer.import(7, &frame).unwrap();
        drop(fd);
        assert!(importer.is_imported(7));
        // Mismo tamaño: los píxeles salen intactos y en el mismo orden.
        let mut output = vec![0; 2 * 2 * 4];
        importer.read_fitted(7, (2, 2), &mut output).unwrap();
        assert_eq!(output, pixels);
        // Lienzo completo en un destino más ancho: márgenes transparentes.
        let mut wide = vec![9; 6 * 2 * 4];
        importer.read_fitted(7, (6, 2), &mut wide).unwrap();
        for row in wide.chunks_exact(6 * 4) {
            assert_eq!(&row[..8], [0; 8]);
            assert_eq!(&row[16..], [0; 8]);
        }
        assert_eq!(&wide[8..16], &pixels[..8]);
        assert_eq!(&wide[32..40], &pixels[8..]);
        importer.forget(7);
        assert!(!importer.is_imported(7));
        assert!(importer.read_fitted(7, (2, 2), &mut output).is_err());
    }
}
