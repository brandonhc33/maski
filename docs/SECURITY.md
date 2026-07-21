# Seguridad y privacidad

## Objetivo

Maski debe poder operar completamente offline. Los frames de la webcam no deben
salir del equipo ni escribirse en disco salvo que el usuario active una función
de grabación explícita.

## Reglas

- Sin telemetría de imagen o video.
- Sin subida automática de diagnósticos.
- CSP estricta antes de una versión pública; el prototipo usa `csp: null` para
  facilitar el desarrollo inicial.
- Permisos Tauri mínimos.
- No ejecutar `sudo` desde la aplicación.
- La carga de `v4l2loopback` se realiza mediante script visible o regla de sistema
  instalada conscientemente por el usuario.
- Validar rutas de modelos y fondos antes de abrir archivos.
- Verificar checksums de modelos descargados.
- Firmar actualizaciones y paquetes de producción.

## Amenazas principales

- Una ruta de modelo maliciosa o manipulada.
- Dependencias nativas comprometidas.
- Escritura accidental a un dispositivo V4L2 equivocado.
- Exposición de frames por logs, crash dumps o archivos temporales.
- Uso de comandos shell construidos con texto no validado.
