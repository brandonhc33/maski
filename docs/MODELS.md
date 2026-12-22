# Modelos de segmentación

## Robust Video Matting MobileNetV3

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

## Modelos por frame

**Longpipe Large es el predeterminado** desde el 22-12-2026: Longpipe gustó en la
prueba con webcam (el perfil usado tenía guardado XL) y, de sus variantes, Large es
el mejor equilibrio de la comparación de abajo. El orden de
`models/registry.json` es el de preferencia. Quien ya tenga otro modelo activo o
guardado en un perfil lo conserva. Estos modelos se descargan en Recorte, tienen una entrada de tamaño fijo (la calidad del perfil no la cambia) y no
guardan memoria entre frames: la estabilidad depende del ajuste de Maski.

### Longpipe (MIT, código y pesos)

[Exportación ONNX oficial](https://huggingface.co/Longpipe/longpipe), fijada a
una revisión y verificada por SHA-256. Se ofrecen Medium (512×320), Large
(640×400) y XL (1280×768), en CPU o CUDA. Sólo se usa el grafo `matting`
horizontal: el estabilizador por flujo óptico vive en su SDK, no en el ONNX.

### MediaPipe Selfie (Apache-2.0)

Exportación de Qualcomm AI Hub v0.64.0, 256×256, siempre en CPU. Se retiró el
08-10-2026 porque en la app no detectaba al usuario (Fase 6 de
`PLAN_MEJORAS.md`) y ha vuelto para probarla otra vez. **La causa sigue sin
conocerse**; `every_model_keeps_the_person_with_extreme_settings` no la reproduce.

### Comparación (22-12-2026)

Fotos de personas recortadas a 1280×720, con ruido y JPEG 80 para parecerse a
una webcam, y su recorte de referencia: los 100 retratos de AIM-500 y 110 de la
validación P3M-500-NP. Longpipe se entrenó con P3M-10k, así que AIM-500 es la
comparación más justa. RVM recibe varias veces el mismo frame antes de medir.
«Error» y «borde» son la diferencia media en milésimas (menos es mejor), «peor
10 %» es el IoU medio en las fotos más difíciles. Máscara cruda del modelo, sin
los ajustes de Maski; 4 hilos de CPU, ONNX Runtime 1.29, sin GPU.

| Modelo | Error AIM / P3M | Borde AIM / P3M | IoU AIM / P3M | Peor 10 % AIM / P3M | CPU p50 (P3M) |
| --- | --- | --- | --- | --- | --- |
| RVM MobileNetV3 256×144 | 22,5 / 13,3 | 100 / 84 | 93,9 / 97,0 | 66 / 88 | 19 ms |
| RVM MobileNetV3 640×360 | 20,2 / 11,5 | 89 / 70 | 94,4 / 97,2 | 69 / 88 | 24 ms |
| RVM ResNet50 640×360 | 23,1 / 12,6 | 94 / 76 | 93,2 / 97,3 | 54 / 87 | 45 ms |
| MODNet 512×288 | 20,2 / 10,0 | 86 / 70 | 94,7 / 97,9 | 68 / 93 | 76 ms |
| MediaPipe 256×256 | 39,2 / 24,5 | 144 / 120 | 88,1 / 94,0 | 39 / 75 | 6 ms |
| Longpipe Medium | 19,7 / 10,1 | 99 / 76 | 93,2 / 97,2 | 59 / 91 | 14 ms |
| Longpipe Large | 14,0 / 9,5 | 86 / 72 | 95,4 / 97,4 | 78 / 91 | 23 ms |
| Longpipe XL | 13,6 / 7,1 | 73 / 56 | 95,4 / 98,0 | 73 / 94 | 75 ms |

Son fotos: no miden el movimiento, donde la memoria temporal de RVM puede pesar
más. Longpipe XS y Small quedan fuera por perder demasiado a la persona, y
MODNet porque cuesta el triple que Longpipe Large sin mejorarlo en AIM-500.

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
  SHA-256, licencia y origen; `fixedInput` si su entrada es fija y `archive`
  con los archivos que se extraen si se publica como ZIP.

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

Entre los RVM, MobileNetV3 es la opción recomendada para menor latencia. ResNet50 pesa más y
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
