# Contribuir

1. Crea una rama desde `main`.
2. Mantén el procesamiento de video fuera de React.
3. Agrega pruebas para cambios en `maski-core`.
4. Ejecuta:

```bash
npm run check
cargo fmt --all --check
cargo test -p maski-core
cargo clippy -p maski-core -p maski-linux -- -D warnings
```

5. Documenta decisiones que cambien el pipeline o sus licencias.
