# Modelos locales

Los modelos ONNX no se versionan ni se incluyen en el ZIP.

Descarga experimental de RVM:

```bash
MASKI_ACCEPT_RVM_GPL=1 ./scripts/download-rvm-model.sh fp16
```

El script crea:

```text
models/rvm_mobilenetv3_fp16.onnx
models/model.onnx -> rvm_mobilenetv3_fp16.onnx
models/model.json
```

La inferencia ONNX y el pipeline nativo están implementados. Los modelos se
seleccionan y descargan desde la pestaña **Recorte**; usa FP32 para CPU o FP16
cuando CUDA, cuBLAS y cuDNN estén disponibles. Sin un modelo, la interfaz muestra
«Sin modelo cargado».

Lee `docs/MODELS.md` antes de distribuir el producto.
