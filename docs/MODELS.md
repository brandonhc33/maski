# Modelos de segmentación

## Opción inicial: Robust Video Matting MobileNetV3

Ventajas:

- Diseñado específicamente para video de personas.
- Usa memoria temporal, por lo que reduce parpadeos entre frames.
- Hay modelos ONNX FP16 y FP32 publicados oficialmente.
- Su repositorio informa compatibilidad con ONNX Runtime CPU y CUDA.

Maski utiliza ONNX Runtime en el backend Rust. FP32 funciona en CPU y CUDA;
FP16 se ofrece para equipos con CUDA, cuDNN y las bibliotecas del toolkit
instaladas. Si CUDA no está completamente disponible, el motor vuelve a CPU.

Desventajas:

- El proyecto y sus pesos se distribuyen bajo GPL-3.0.
- Tiene múltiples entradas y salidas recurrentes, por lo que la integración es
  más compleja que un segmentador cuadro a cuadro.
- Antes de distribuir Maski comercialmente hay que revisar la compatibilidad de
  licencias y decidir si el modelo se descarga aparte, se reemplaza o se entrena
  uno propio.

## Alternativas a evaluar

### MODNet

Buena calidad de matting en imágenes, arquitectura relativamente sencilla. Hay
que revisar cuidadosamente la procedencia y licencia de cada conversión ONNX.

### MediaPipe Selfie Segmentation (integrado)

Maski ofrece `mediapipe-selfie-fp32` como modo de bajo consumo y opción sin
GPL. Es el modelo cuadrado de Google MediaPipe (Apache-2.0) exportado a ONNX
por Qualcomm AI Hub Models v0.64.0, cuya tarjeta y `LICENSE` declaran
Apache-2.0 y remiten a la licencia de MediaPipe. Se descarga del ZIP fijo de
esa versión (`mediapipe_selfie-onnx-float.zip`, SHA-256 `11a27ef3…`) y se
instalan sólo `mediapipe_selfie.onnx` y sus pesos externos
`mediapipe_selfie.data`, cada uno con su SHA-256 del registro.

- Entrada `image` RGB NCHW 0..1 de 256×256 y salida `mask` sigmoide; el frame
  se escala sin conservar la proporción, como hace el grafo de MediaPipe.
- Sin memoria temporal: el suavizado temporal de Maski es el único filtro
  entre frames. La calidad del perfil no cambia su entrada.
- Corre siempre en CPU (pocos milisegundos) y no carga CUDA, aunque esté
  disponible.
- El detalle de cabello y bordes suele ser menor que con RVM; conviene
  compararlo en la cámara y escena reales.

### Modelo propio

La opción más segura para una distribución comercial y una identidad técnica
propia, pero requiere datasets, entrenamiento, evaluación y mantenimiento.

## Política del repositorio

- Los archivos `.onnx` están excluidos de Git.
- Todo modelo debe tener un manifiesto con nombre, versión, checksum, licencia y
  URL de origen.
- La UI debe mostrar el modelo activo y su backend.
- El motor debe funcionar en CPU aunque CUDA no esté disponible.

## Registro y comandos

Las variantes compatibles están declaradas en `models/registry.json`, un objeto
con dos secciones:

- `families`: contrato de cada familia. `image` describe el frame (nombre,
  NCHW, RGB, rango 0..1 y `fixedSize` si el tamaño es fijo), `parameters` las
  entradas escalares, `recurrent` los pares de estado que pasan de un frame al
  siguiente, `alpha` la salida de la máscara (0..1) e `ignoredOutputs` las
  salidas que Maski no usa. Al cargar un modelo se comprueba que la sesión
  ONNX declara exactamente esas entradas y salidas: un archivo de otra
  familia falla antes del primer frame.
- `models`: cada variante descargable, con su familia, precisión, tamaño,
  SHA-256, licencia y origen.

Se administran con un único script:

```bash
./scripts/manage-models.sh list

MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh download rvm-mobilenetv3-fp32
MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh download rvm-mobilenetv3-fp16
MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh download rvm-resnet50-fp32
MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh download rvm-resnet50-fp16

MASKI_ACCEPT_RVM_GPL=1 ./scripts/manage-models.sh activate rvm-mobilenetv3-fp32
./scripts/manage-models.sh verify
```

MobileNetV3 es la opción recomendada para menor latencia. ResNet50 pesa más y
el proyecto oficial describe su mejora como pequeña; conviene medirlo en la
cámara y escena reales. La interfaz sólo permite seleccionar modelos ya
descargados y puede cambiarlos mientras el pipeline continúa publicando frames.

En CachyOS/Arch, la aceleración FP16 requiere además las bibliotecas nativas:

```bash
sudo pacman -S --needed cuda cudnn
./scripts/check-system.sh
```

Tener solamente el controlador NVIDIA y `nvidia-smi` no basta. Maski habilita
CUDA únicamente cuando también detecta `libcudart`, `libcublas` y `libcudnn`.
