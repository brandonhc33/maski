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

El modelo sólo se detecta en el estado actual del proyecto. La inferencia ONNX
y el pipeline de video real todavía no están implementados; se continúa usando
`NoopSegmenter`.

Lee `docs/MODELS.md` antes de distribuir el producto.
