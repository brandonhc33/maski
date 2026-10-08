# Carga de miniaturas en WebKitGTK — 2026-10-08

## Problema y corrección

Las miniaturas de la biblioteca aparecían vacías en desarrollo. Los PNG
guardados contienen imagen, pero WebKitGTK rechaza la carga de `asset://`
desde el origen `http://127.0.0.1:1420` con el modo predeterminado de `<img>`.
El diagnóstico de dibujo de ventana ya registraba este fallo independiente.

Se añade `crossOrigin="anonymous"` a las imágenes de la biblioteca. La petición
CORS explícita utiliza la cabecera `Access-Control-Allow-Origin` que el
protocolo de assets de Tauri ya devuelve para el origen de la ventana.

## Comprobación nativa

Se copiaron los fondos a `/tmp/maski-thumbnail-diagnostico/data` y se abrió
Maski mediante WebKitWebDriver en una sesión D-Bus aislada, conservando
X11 y `WEBKIT_DISABLE_DMABUF_RENDERER=1`. No se inició el motor ni se usó la
webcam; los datos personales originales no se modificaron.

| Variante | Resultado de las tres miniaturas |
| --- | --- |
| Desarrollo anterior al cambio | `naturalWidth=0` en las tres. |
| Mismo proceso, nuevas imágenes con CORS explícito | `naturalWidth=320` en las tres. |
| Nuevo proceso de desarrollo, componente corregido | `naturalWidth=320` en las tres. |
| Binario de producción recompilado, componente corregido | 320×180 y `crossOrigin=anonymous` en las tres. |

El binario de producción se compiló con
`cargo build --release --bin maski-app --features tauri/custom-protocol`.
Los scripts y logs de estas comprobaciones están en
`/tmp/maski-thumbnail-diagnostico`.

## Comprobaciones automatizadas

El simulador de assets de UI devuelve ahora la cabecera CORS del origen de
la app. La prueba de importación comprueba que la petición real del navegador
envía `Origin` y que la miniatura se decodifica a 320 px.

- `cargo fmt --all --check`: pasa.
- `cargo clippy --workspace --all-targets -- -D warnings`: pasa.
- `cargo test --workspace`: 96 pasan, 8 ignorados, ninguno falla.
- `npm run check`: pasa.
- `npm run test:ui`: los 20 tests pasan.

Esta corrección corresponde a las miniaturas de la biblioteca; no evalúa la
calidad del JPEG de vista previa ni de la segmentación. No se modifican ni
se marcan otros puntos del plan. No se actualiza la instalación local.
