# Animaciones de prueba

`variable-delays.gif` y `variable-delays.webp` se generaron para estas pruebas
con Pillow; no contienen material externo. Son 64×36, con frames uniformes
rojo, azul y verde, retrasos de 100, 300 y 200 ms y bucle infinito. Una vuelta
dura 0,6 s. Verifican el sondeo sin duración total en WebP, la conversión a
H.264 con tiempos variables y la selección de la ruta de importación en la UI.

`preview.mp4` es un patrón `testsrc2` generado con FFmpeg (128×72, 30 FPS,
0,8 s, H.264 sin audio). Las pruebas de interfaz reproducen este archivo
para verificar la previsualización real, su silencio y el cambio de calidad
bajo la CSP de producción.
