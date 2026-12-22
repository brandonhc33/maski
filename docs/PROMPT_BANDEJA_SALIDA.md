# Prompt para continuar: bandeja, cámara virtual en reposo y autoarranque

Copiar en una sesión nueva desde la raíz de Maski:

```text
Continúa el plan docs/PLAN_BANDEJA_SALIDA.md en la rama `bandeja-salida`
(creada desde `main`). Léelo entero antes de empezar: las decisiones de la
sección 3 ya están tomadas y la sección 4 dice qué va en cada punto y cómo se
comprueba. Antes de tocar código lee también docs/ARCHITECTURE.md («Captura y
salida», «Estado y comunicación con React» y «Espera y espejos») y
docs/TEST_PLAN.md («Validación nativa automatizada» y «Pruebas ignoradas»).
Sigue con el primer punto que no esté marcado como hecho.

Reglas: responde y documenta en español; comentarios del código en español
con el estilo existente; mensajes de commit en inglés. Un commit por punto
del plan, marcándolo como hecho con lo que se comprobó. Consulta antes de
cualquier cambio de comportamiento que no esté decidido en el plan. Si añades
una dependencia, verifica su versión y licencia el mismo día. Antes de cada
commit pasa cargo fmt --all --check, cargo clippy --workspace --all-targets
-- -D warnings (haz `touch` de los archivos tocados), cargo test --workspace,
npm run check y, si tocas la interfaz, npm run test:ui. Pruebas
proporcionadas: unitarias, de interfaz con el mock y comprobaciones cortas;
nada de soaks ni mediciones largas salvo que te las pida.

En mi escritorio:
- No abras la GUI de Maski. Para ver el aspecto, copia
  ~/proyectos/maski-probes/v52/shot.spec.js a tests/zz-shot.spec.js,
  adáptalo, ejecútalo con SHOT=/ruta.png npx playwright test
  tests/zz-shot.spec.js y bórralo después.
- No ejecutes el arnés nativo (scripts/native-validation/run.mjs) sin
  avisarme.
- Antes de una prueba que abra /dev/video0 o escriba en /dev/video10,
  comprueba con fuser que nadie los usa (puedo estar en una llamada).
- El experimento de navegadores está en /tmp/maski-camara-prueba/ (Chrome del
  sistema y Firefox de Playwright, sin ventana y con perfiles temporales).
- Las pruebas del autoarranque usan carpetas temporales, nunca mi
  ~/.config/autostart.

Al cerrar el plan, fusiona la rama en `main` sin subir nada y avísame qué
tengo que probar yo (sección 6 del plan). No subas nada sin que te lo pida.
```
