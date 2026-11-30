# Masaya

Espeja y controla dispositivos Android desde el Mac. App nativa en Rust para **macOS 14 o superior en
Apple Silicon**, construida con [NSH](https://crates.io/crates/nsh-core) sobre `crates/masaya-core`, sin
Chromium ni Node. Pensada para QA, sin instalar scrcpy.

Sitio y descargas: **[masaya.momotombo.dev](https://masaya.momotombo.dev)**.

> **Windows, Linux y Mac Intel ya no tienen soporte.** La última versión para ellos es la app Electron
> [v0.3.3](https://github.com/momotombodevs/masaya-mirror/releases/tag/v0.3.3), que no recibe más
> correcciones. La decisión está en [ADR-0004](docs/adr/0004-app-nativa-con-nsh.md).

## Qué hace hoy

- **Lista de dispositivos** con su estado (conectado, sin autorizar, desconectado) y qué hacer en cada caso;
  se actualiza sola.
- **Espejo** del teléfono en su propia ventana, varios a la vez, con video H.264 o H.265 decodificado por
  hardware (VideoToolbox).
- **Wi-Fi por QR:** «Conectar por Wi-Fi…» muestra un QR que el teléfono escanea en «Depuración
  inalámbrica»; la app lo vincula y lo conecta. Los teléfonos por Wi-Fi se pueden desconectar desde la
  lista.
- **Control con mouse y teclado:** toques, arrastre, rueda y trackpad, teclado (incluye acentos y símbolos),
  clic derecho como «Atrás» y clic central como «Inicio».
- **Captura** (`⇧⌘S`) **y grabación** (`⇧⌘R`) en MP4 o GIF.
- **Audio** del teléfono, **portapapeles compartido** e **instalar APK** arrastrando el archivo.
- **Ajustes** (`⌘,`): calidad de imagen, H.264 o H.265, idioma en vivo, opciones del teléfono y
  diagnóstico para reportar problemas.

`scripts/bundle-macos.sh` arma `Masaya.app` y su DMG; la versión firmada y notarizada con el Developer
ID se publica desde el workflow **Release** ([docs/RELEASING.md](docs/RELEASING.md)). Las actualizaciones
siguen siendo manuales, desde GitHub Releases.

## Requisitos

| Herramienta                  | Versión             | Para qué                                                  |
| ---------------------------- | ------------------- | --------------------------------------------------------- |
| macOS                        | 14 o superior       | Apple Silicon                                             |
| Rust                         | 1.88 o superior     | Compilar ([rustup](https://rustup.rs))                    |
| adb (Android platform-tools) | cualquiera reciente | Comunicarse con el dispositivo. **La app no lo incluye.** |

En el teléfono: activa las **Opciones de desarrollador** y la **Depuración USB**.

La app busca `adb` en `ADB_PATH`, `ANDROID_HOME`, `ANDROID_SDK_ROOT`, las rutas habituales del SDK y el
`PATH`. La forma más rápida de tenerlo: `brew install android-platform-tools`.

## Empezar

```bash
./scripts/setup-scrcpy.sh   # descarga scrcpy-server si falta y verifica su SHA-256
cargo run -p masaya-nsh     # abre la app
cargo test                  # tests del core y de la app
```

`resources/scrcpy-server/scrcpy-server.jar` ya está en el repositorio; el script lo descarga de la
release oficial de scrcpy solo si falta y falla si el hash no coincide.

Para tener la app como la instala un usuario, con icono y en el Dock con su nombre:

```bash
./scripts/bundle-macos.sh --dmg   # target/bundle/Masaya.app y Masaya-<versión>-arm64.dmg, firmados ad hoc
open target/bundle/Masaya.app
```

Los comandos de CI, tal cual (el core corre en Linux y la app en macOS):

| Comando                                                             | Qué hace                                |
| ------------------------------------------------------------------- | --------------------------------------- |
| `cargo fmt --all --check`                                           | Formato de todo el workspace            |
| `cargo clippy -p masaya-core --all-targets --locked -- -D warnings` | Lint del core (cualquier sistema)       |
| `cargo test -p masaya-core --locked`                                | Tests del core (cualquier sistema)      |
| `cargo clippy -p masaya-nsh --all-targets --locked -- -D warnings`  | Lint de la app (solo macOS)             |
| `cargo test -p masaya-nsh --locked`                                 | Tests de la app (solo macOS)            |
| `cargo build --release --locked -p masaya-nsh`                      | Binario optimizado en `target/release/` |

## Cómo está organizado

```
crates/
  masaya-core/   adb y protocolo scrcpy, sin dependencias de interfaz (compila en cualquier sistema)
  masaya-nsh/    la app de macOS: pantallas NSH, vista nativa del espejo y entrada de mouse y teclado
build/           icon.png (la fuente del icono) y Masaya.entitlements (los de la firma)
resources/       scrcpy-server.jar que se copia al teléfono
scripts/         setup-scrcpy.sh; bundle-macos.sh (la .app y el DMG), check-version.sh y workspace-version.sh para publicar
docs/            sitio web (inicio y privacidad), arquitectura, decisiones (ADR), planes y publicación
```

Para el detalle, lee [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Solución de problemas

- **«No encontramos adb»:** instala platform-tools o define `ADB_PATH` con la ruta del ejecutable y pulsa
  Reintentar.
- **El dispositivo aparece «Sin autorizar»:** desbloquea el teléfono y acepta el diálogo de depuración USB.
- **«Falta scrcpy-server»:** ejecuta `./scripts/setup-scrcpy.sh`.

## Licencia

[MIT](LICENSE). `scrcpy-server.jar` (Apache 2.0) y las fuentes del sitio (SIL OFL 1.1) tienen sus propias
licencias: ver [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
