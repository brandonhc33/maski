# Plan: perfiles en la bandeja, cámara virtual en reposo y abrir al iniciar sesión

Fecha: 17-10-2026. Rama `bandeja-salida`, creada desde `main` (`2961aa6`, que
ya incluye `fondos-separados`).
Estado: **cerrado** (18-10-2026). Punto 1 hecho el 17-10-2026 y puntos 2, 3 y
4 el 18-10-2026; fusionado en `main` por avance rápido, sin subir. El arnés
nativo pasó el 18-10-2026 (sección 4, al final); quedan tus pruebas a mano
(sección 6).

Objetivo:

- Cambiar de perfil desde la bandeja, con el origen guardado en él.
- Que «Maski Virtual Camera» aparezca en Chrome, Zen, Discord o Zoom desde que
  se abre Maski, sin cerrarlos.
- Una opción para abrir Maski al iniciar sesión, oculto en la bandeja.

## 1. Cómo está hoy (verificado)

Bandeja y perfiles:

- Menú de `tray.rs`: Abrir Maski · Iniciar · Pausar · Detener · Fuente (Cámara
  / veadotube) · Salir. «Iniciar» arranca el último perfil con sus ajustes, su
  origen y su expresión (`start_last_profile_locked`). «Fuente» cambia el
  origen en caliente y lo guarda en ese perfil (`set_tray_source_impl`); la
  ventana lo adopta por `engine-status-changed`. No se puede elegir perfil.
- En la ventana, el selector lista los perfiles de la cámara en uso. Elegir
  uno aplica ajustes, fondos, origen y expresión, en caliente con el motor en
  marcha; modelo, resolución y FPS cuentan al siguiente Iniciar. El
  autoguardado deja el perfil en `lastProfileId` y `activeProfileIds`.
- Cerrar la ventana sólo la oculta y la WebView sigue viva; Maski es de
  instancia única.
- Tus perfiles: Reunión, Zoom y Meet, los tres de `/dev/video0` a 1280×720 y
  30 FPS; Zoom con veadotube y los otros dos con la cámara.

Cámara virtual:

- `v4l2loopback` 0.15.4 con `exclusive_caps=1` (`/etc/modprobe.d/maski.conf`):
  `/dev/video10` sólo se anuncia como cámara mientras alguien escribe en ella.
  Sin emisor es «Video Output» y ningún navegador la lista.
- Maski abre la salida en `run_service` al Iniciar, con el formato del perfil,
  y la cierra al Detener. Por eso no basta con tener Maski abierto.
- Experimento del 17-10-2026 (`/tmp/maski-camara-prueba/`: tu Chrome 155 y el
  Firefox de Playwright, sin ventana y con perfiles temporales; emisor de
  prueba con FFmpeg):
  - Empezar o dejar de emitir no genera eventos udev.
  - Chrome la ve en caliente: aparece en la misma página (con `devicechange`,
    que Meet escucha), al recargar y en pestañas nuevas; al parar el emisor
    desaparece.
  - Firefox (base de Zen) guarda la lista por pestaña: ni a los 15 s ni al
    recargar; sí en una pestaña nueva.
  - Sin comprobar: Discord (usa su propio motor de video), Zoom y los
    navegadores con ventana.
- El arnés nativo exige los nodos libres tras detener (`nodesFree` en
  `engine`, `cycles`, `library`, `browsers` y `video`), y `browsers` ya
  comprueba que los navegadores listan Maski con el motor en marcha.

Inicio de sesión y configuración:

- No hay autoarranque. `install-local.sh` instala `~/.local/share/maski/maski`,
  el enlace `~/.local/bin/maski` y `maski.desktop`; el `.deb` y el AppImage se
  publican en GitHub Releases.
- No hay sección de configuración: la cabecera tiene el selector de perfil,
  «Actualizar todo» y los controles de la ventana.

## 2. Diseño

### Perfil en la bandeja

- Submenú «Perfil» entre «Detener» y «Origen», con un elemento marcable por
  cada perfil de la cámara del último perfil (la misma lista que el selector
  de la ventana) y la marca en el activo. Sin perfiles, un elemento
  desactivado: «Sin perfiles guardados».
- Elegir uno lo aplica en Rust (`select_tray_profile`): ajustes y fondos,
  origen y expresión, como «Iniciar» pero sin arrancar. Guarda `lastProfileId`
  y `activeProfileIds` sin reescribir el perfil y emite `profile-selected`; la
  ventana lo aplica sin volver a cambiar el origen (como al abrirse) y su
  selector lo marca.
  - Con el motor en marcha, en caliente y sin cerrar la cámara virtual;
    modelo, resolución y FPS cuentan al siguiente Iniciar, como en la ventana.
  - Detenido, queda elegido y «Iniciar» arranca con él.
  - Durante un inicio o una detención se desactiva, como el submenú de origen.
- El submenú se reconstruye al abrir y cuando cambian la lista, los nombres o
  el perfil activo (tras `save_profile` y `delete_profile`); el autoguardado
  sin cambios de lista no lo toca.
- «Fuente» pasa a llamarse «Origen», como en la ventana desde `5ad7bd5`.

### Cámara virtual en reposo

- Al abrir Maski (en `setup`, tras la migración de fondos) y cada vez que el
  motor se detiene, la salida queda abierta en reposo. Un hilo
  `maski-reposo` publica la vista de espera del último perfil: su fondo de
  espera con sus espejos o, sin fondo, el oscuro `#171923`, con el formato de
  ese perfil (1280×720 a 30 FPS con los tuyos; sin perfiles, ése mismo).
  Reutiliza `OutputCompositor` en espera: un fondo de video sólo avanza si hay
  un consumidor (como en Pausa) y una imagen se convierte una vez y después
  sólo se reescribe.
- Al Iniciar, el servicio recibe la salida ya abierta, sin cerrarla: Maski no
  desaparece de las llamadas. Al Detener, o si el inicio falla, vuelve al
  reposo.
- Otro formato al Iniciar: sin consumidor, la salida se cierra y se reabre con
  el nuevo; con una llamada leyendo, el inicio se rechaza con un mensaje que
  pide cerrarla o usar un perfil con el formato en curso. Con tus perfiles no
  ocurre.
- Con el motor detenido, cambiar el perfil, el fondo de espera o sus espejos
  actualiza la imagen en reposo.
- Sin cámara virtual (módulo sin cargar o sin «Maski Virtual Camera») no hay
  reposo; se reintenta cuando la vigilancia de dispositivos avisa de cambios,
  por ejemplo al cargar el módulo.
- La detección de consumidores también funciona en reposo: el estado del motor
  y el tooltip de la bandeja dicen si una llamada está viendo la imagen de
  espera.
- **Cambio visible:** «Detener» apaga la webcam y el modelo, pero Maski sigue
  en las llamadas con la imagen de espera; sólo «Salir» cierra la cámara
  virtual.

### Abrir al iniciar sesión (opcional)

- Botón «Configuración» (engranaje) en la cabecera, junto a «Actualizar
  todo», que abre un diálogo con la casilla «Abrir Maski al iniciar sesión, en
  la bandeja», desactivada por defecto. Ayuda: así la cámara virtual está
  disponible antes de abrir Chrome, Zen, Discord o Zoom.
- Activarla escribe `$XDG_CONFIG_HOME/autostart/maski.desktop` (por defecto
  `~/.config/autostart`) con el ejecutable en uso (`$APPIMAGE` en un AppImage)
  y `--bandeja`; desactivarla lo borra. El archivo es el estado, sin una
  preferencia aparte. Si apunta a otro ejecutable (por ejemplo, el de `tauri
  dev`), el diálogo lo indica y volver a activarla lo actualiza.
- La ventana se crea oculta y `setup` la muestra, salvo con `--bandeja`: el
  icono queda en la bandeja y la cámara virtual en reposo. Abrir Maski otra
  vez muestra la ventana (instancia única).
- `uninstall-local.sh` borra también el autoarranque.

## 3. Decisiones (17-10-2026)

1. **Cámara virtual en reposo:** sí, con el fondo de espera del perfil.
2. **Abrir al iniciar sesión:** sí, opcional y desactivado por defecto, en la
   configuración.
3. **Encender la webcam sola cuando una llamada elige Maski:** no por ahora
   (sección 5).
4. **Bandeja:** submenú «Perfil» como en la sección 2 y «Fuente» → «Origen».
5. **Git:** `fondos-separados` fusionado en `main` por avance rápido (sin
   subir) y esta rama creada desde ahí. Un commit por punto y, al cerrar, la
   fusión en `main`, sin subir.
6. **Reposo** (18-10-2026): sin `exclusive_caps=1` no hay reposo (los
   navegadores no la listan igualmente y tenerla abierta impediría recargar el
   módulo como propone la ventana); la detección de consumidores con avisos de
   inotify también en marcha; un cambio sólo de FPS cuenta como otro formato.

## 4. Puntos

Cada punto es un commit y se marca como hecho con lo que se comprobó. Sin
soaks: el bucle de la cámara no cambia, sólo quién abre el descriptor de la
salida.

1. **Perfil en la bandeja** (hecho). Submenú «Perfil» entre «Detener» y
   «Origen» (antes «Fuente»), con un icono de persona; cada perfil es un
   `CheckMenuItem` con id `profile:<id>` y el nombre con `&` escapado (el
   menú nativo lo usa para los atajos). `select_tray_profile_impl` (bajo
   `engine_operation`) guarda la elección con `preferences::select`, aplica
   ajustes y fondos, la fuente con `set_source_locked` y la expresión, y
   emite `profile-selected` con el `PreferencesStore`; queda elegido aunque
   falle un fondo o la fuente, como en la ventana, y el fallo abre la
   ventana como los demás de la bandeja. `save_profile` y `delete_profile`
   releen los perfiles en un hilo aparte (en el principal se bloquearía con
   `sync_tray`) y el submenú sólo se rehace si cambian la lista o los
   nombres; la marca y el desactivado durante un inicio o una detención los
   pone `sync_tray`. `profiles.json` tiene ahora un candado de proceso: la
   bandeja guarda desde otro hilo que la ventana y antes podía perderse una
   escritura. En la ventana, `followTrayProfile` aplica el perfil como al
   abrirse pero sin `apply_profile_source`, y un autoguardado que termina
   después de una elección en la bandeja ya no vuelve a marcar el perfil
   anterior (ni le guarda los ajustes del nuevo).
   Comprobado el 17-10-2026: unitarias de la lista y la marca (la cámara del
   activo, sin último perfil el primero, sin perfiles vacía), de elegir sobre
   un `profiles.json` temporal (cambian `lastProfileId` y `activeProfileIds`,
   los perfiles quedan idénticos y un id borrado no cambia nada) y del `&`;
   `npm run test:ui` con 40 pruebas, una nueva: detenida y en marcha la
   ventana sigue a `profile-selected` (selector, origen, FPS, fondo de color
   y autoguardado con la fuente y la expresión del perfil) sin
   `apply_profile_source`, `set_source`, `start_engine` ni `stop_engine`, y
   la carrera con un autoguardado retenido (sin el guardia, la prueba falla).
   «Con el motor detenido no arranca nada» no tiene prueba unitaria: las
   funciones necesitan un `AppHandle` real; lo cubren la prueba de interfaz
   (sólo el lado de la ventana) y el nuevo escenario `tray` del arnés: los
   dos submenús, que el submenú se rehace al guardar un perfil y marca el
   último, elegir detenido (la ventana lo sigue, `lastProfileId`, la marca,
   el motor sigue detenido y sin `apply_profile_source`), Iniciar desde la
   bandeja y elegir en marcha (la salida publica el fondo del perfil, la
   cámara virtual sigue con un solo descriptor y sin reiniciar el motor).
   El arnés se ejecutó el 18-10-2026 (ver al final de la sección).
2. **Cámara virtual en reposo** (hecho). Módulo `idle_output.rs`: con el
   motor detenido, el hilo `maski-reposo` mantiene abierta «Maski Virtual
   Camera» y publica la vista de espera a los FPS de la salida.
   `StandbyFrames` usa `OutputCompositor::in_standby` (sin fundido inicial) y
   `compose_standby_into`, que no prepara el fondo habitual (un video habitual
   ni arranca); sólo recompone y convierte si cambia lo que se ve (fondo de
   espera, sus espejos y el de composición), si avanza un video de espera
   porque alguien mira o mientras el fondo no está listo; si no, reescribe el
   último frame convertido. Se abre en `setup` (`open_at_launch`, en
   `spawn_blocking`, con los ajustes del último perfil si la ventana aún no
   envió los suyos), al detener y si falla un inicio (`resume`), con el
   formato del último perfil (1280×720 a 30 FPS sin perfiles);
   `device_watch` lo reintenta al cambiar `/dev`. Al Iniciar, `check_start`
   (antes de cargar el modelo) y `claim` (justo antes de `service::start`,
   para congelar la imagen lo menos posible) aplican las reglas con ancho,
   alto y FPS: el mismo formato pasa el descriptor al servicio
   (`OutputConfig.device`); otro sin lector la reabre; otro con una llamada
   leyendo rechaza el inicio («Una llamada está usando la cámara virtual a
   1280×720 a 30 FPS. Ciérrala o usa un perfil con ese formato…»). El hilo
   `maski-output` devuelve la salida al terminar (`ServiceHandle::stop` y
   `StartError`), salvo si falló una escritura. Sólo «Salir» (`quit_impl`)
   la cierra. `EngineStatus.idle_output`, el mensaje «Motor detenido · la
   cámara virtual muestra la imagen de espera» (o «· una llamada ve la imagen
   de espera») y el tooltip de la bandeja lo indican. La detección de
   consumidores, compartida por el servicio y el reposo, barre `/proc` cuando
   `DeviceOpenWatcher` avisa (inotify `IN_OPEN|IN_CLOSE` sobre el propio
   nodo; `nix` gana la feature `poll`), cada 500 ms mientras confirma un
   cambio y cada 5 s como respaldo; sin inotify, cada 500 ms como antes.
   Comprobado el 17-10-2026: unitarias de la tabla de formatos y el mensaje,
   de la imagen de espera (sin fondo `#171923`, con imagen, espejo de espera
   y espejo de composición), de que una vista sin cambios se convierte una
   sola vez y, en `maski-linux`, de los avisos de apertura y cierre. Con
   `/dev/video0` y `/dev/video10` libres, las ignoradas
   `keeps_the_virtual_camera_announced_from_idle_to_running_and_back` en
   debug y release (480–492 muestras cada 5 ms sin un hueco en el anuncio; el
   mismo descriptor de reposo a marcha y de vuelta; la imagen de espera en los
   tres momentos; la detección de consumidores en reposo, con y sin llamada;
   deja de anunciarse al cerrarla) y `measures_the_idle_output_cpu` en
   release, 20 s a 1280×720 y 30 FPS con una imagen de 1920×1080:
   `maski-reposo` 0,5 %; `maski-consumer` 3,2–3,4 % con el barrido cada
   500 ms y 0,9–1,3 % con los avisos; el lector recibe 30,0 FPS. Otro
   proceso, quizá Discord, abre el nodo cuatro veces cada 3 s mientras se
   anuncia. Experimento de navegadores con el binario de esa prueba como
   emisor: Chrome ve el reposo en la misma página sin recargar (con
   `devicechange`), al recargar y en pestaña nueva, y lo pierde al cerrarse;
   Firefox, sólo en pestaña nueva. El 18-10-2026, `cargo test --workspace`,
   clippy y `npm run test:ui` (40 pruebas; detenido, el mock queda en reposo
   con su mensaje). Arnés: `nodesFree(pid)` acepta la salida en manos de
   Maski con un descriptor (sin pid, con la app cerrada, la exige libre);
   `errors` espera la salida en reposo tras el error, y `browsers` abre
   Chrome antes de Iniciar: lista la cámara y recibe la espera en reposo,
   Maski cuenta la llamada, con la misma pista Iniciar pasa al verde y
   Detener vuelve a la espera sin cortarla, y después las 5 rondas en marcha.
   El arnés se ejecutó el 18-10-2026 (ver al final de la sección).
3. **Abrir al iniciar sesión** (hecho). Módulo `autostart.rs`, con la
   carpeta y el ejecutable como parámetros (sólo `environment` lee
   `XDG_CONFIG_HOME`, `HOME`, `APPIMAGE` y `current_exe`): activar escribe
   `maski.desktop` por un temporal en la misma carpeta, con
   `Exec="<ejecutable>" --bandeja` según las reglas de la especificación
   (comillas, barras invertidas dobles y `%%`); desactivar lo borra y
   repetir cualquiera de los dos no cambia nada. `XDG_CONFIG_HOME` vacía o
   relativa se ignora, como manda la especificación. Al leerlo, `Hidden=true`
   o `X-GNOME-Autostart-enabled=false` (cómo lo desactivan KDE y GNOME sin
   borrarlo) cuentan como desactivado, y un ejecutable distinto, también a
   través de enlaces, se devuelve en `otherExecutable`. Comandos
   `get_autostart` y `set_autostart`. La ventana se crea oculta
   (`visible: false`) y `setup` la muestra salvo con `--bandeja`, que además
   desactiva la vista previa como al ocultarla. Botón «Configuración»
   (engranaje) tras «Actualizar todo»: el diálogo (`SettingsDialog`) tiene la
   casilla, la ayuda con la ruta del archivo, el aviso de otro ejecutable
   («Desactívala y vuelve a activarla para usar este») y el error; mientras
   escribe muestra lo elegido y, si falla, vuelve a lo que dice el archivo.
   `uninstall-local.sh` borra el autoarranque si abre esa instalación y, si
   abre otro ejecutable, lo conserva con un aviso, como el enlace de
   `~/.local/bin`.
   Comprobado el 18-10-2026: 7 unitarias en carpetas temporales (contenido
   del `.desktop` sin temporales; `Exec` con espacios, `ñ`, comillas, `$`,
   `` ` ``, `%` y barras invertidas de ida y vuelta, y una ruta con salto de
   línea rechazada; `$APPIMAGE` frente a la copia montada, vacía o relativa;
   `XDG_CONFIG_HOME` vacía, relativa o sin `HOME`; activar y desactivar dos
   veces, sin carpeta; otro ejecutable y reactivar; un `.desktop` de otra
   herramienta con un enlace, `%U` y otro grupo, y los dos desactivados por el
   escritorio); tu `~/.config/autostart` quedó sin tocar. `npm run test:ui`
   con 42 pruebas, dos nuevas: el diálogo (desactivada por defecto, ayuda con
   la ruta, activar, Escape devuelve el foco, se relee al abrir, desactivar,
   sin `start_engine` ni `stop_engine`) y otro ejecutable con un error al
   desactivar (alerta, la casilla y el aviso siguen, reintentar, reactivar
   sin aviso). Capturas a 1280×720 y 960×640: la cabecera, el diálogo
   desactivado y con otro ejecutable y un error. `uninstall-local.sh` en un
   `HOME` temporal con espacios: borra el autoarranque de esa instalación y
   conserva el de otro ejecutable. Arnés: escenario `autostart` (con
   `--bandeja` la ventana queda oculta, con la bandeja y la cámara virtual en
   reposo; abrir Maski otra vez la muestra) y, en `engine`, la ventana se
   muestra sin `--bandeja`. El arnés se ejecutó el 18-10-2026 (ver abajo).
4. **Documentación y cierre** (hecho). ARCHITECTURE: en «Captura y salida»,
   el reposo, la entrega del descriptor, las reglas de formato y la detección
   de consumidores con inotify; en «Estado y comunicación con React», la
   bandeja (submenús «Perfil» y «Origen», `profile-selected`,
   `followTrayProfile`, el candado de `profiles.json` y el tooltip), abrir al
   iniciar sesión y los comandos `get_autostart` y `set_autostart`;
   `DeviceOpenWatcher` en `maski-linux`, y «Fondo / Recorte / Origen» y el
   diálogo «Configuración» en `App.tsx`. README: el reposo (Detener frente a
   Salir y el formato con una llamada leyendo), la bandeja, el autoarranque
   en la instalación y la desinstalación, «Fondo / Recorte / Origen», el
   submenú «Origen» y que recargar o descargar v4l2loopback exige salir de
   Maski. TEST_PLAN: las dos ignoradas nuevas (`MASKI_IDLE_SECONDS` y
   `MASKI_VIRTUAL_CAMERA`), `nodesFree` y los escenarios `tray`, `autostart`
   y `browsers` en el arnés, los navegadores en reposo en Compatibilidad,
   «Fondo, Recorte y Origen» y el submenú «Fuente» → «Origen».

**Arnés nativo, 18-10-2026** (lo ejecutaste tú, con la versión de `main`):
pasan `engine`, `cycles` y `errors` (con la salida en reposo tras detener y
tras el error, y la ventana visible al abrir), `library`, `tray`, `autostart`,
`browsers` (Chrome lista Maski en reposo y recibe la imagen de espera, y la
misma pista sigue viva al Iniciar y al Detener) y `video` (35 de 36). Dos
fallos fueron del arnés y se corrigieron después: `tray` partía de los perfiles
de ejecuciones anteriores en `/tmp/maski-native` (`library` cambia el fondo
del último y con dos «Color & prueba» el clic por nombre elegía el otro), así
que ahora borra `profiles.json` al empezar; `video` exigía dos variantes,
pero un video mayor que 1920×1080 guarda también la original desde
`7978da0`. El arnés necesita el `python3` del sistema: el de mise no tiene
numpy ni Pillow.

## 5. Ideas aparte (fuera de este plan)

- Encender la webcam y el modelo cuando una llamada abre Maski y apagarlos
  cuando la suelta; la detección de consumidores ya existe.

## 6. Pruebas tuyas al terminar

- Con Maski abierto y detenido: Chrome o Meet ven «Maski Virtual Camera» sin
  reiniciar (la lista se actualiza sola o al recargar); en Zen, en una pestaña
  nueva; probar Discord y Zoom.
- En una llamada, Iniciar, Pausar y Detener: la cámara no se corta; detenido
  se ve la imagen de espera.
- Elegir perfiles desde la bandeja con la cámara detenida y en marcha (Zoom
  pasa a veadotube; Reunión y Meet, a la cámara).
- Activar «Abrir Maski al iniciar sesión» desde la versión instalada y cerrar
  e iniciar sesión: la ventana no aparece, el icono sí y la cámara virtual ya
  está en Chrome; abrir Maski desde el menú muestra la ventana.
