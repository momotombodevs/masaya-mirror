# Changelog

Los cambios importantes de Masaya. El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/)
y las versiones, [SemVer](https://semver.org/lang/es/).

## [0.4.0] - sin publicar

### Cambiado

- Masaya es ahora una app nativa de macOS escrita en Rust con [NSH](https://crates.io/crates/nsh-core),
  sin Chromium ni Node: usa unas 6 veces menos memoria y unas 4 veces menos CPU que la app Electron
  ([ADR-0004](docs/adr/0004-app-nativa-con-nsh.md)).
- El video se decodifica por hardware con VideoToolbox y se dibuja en una vista nativa.
- Captura con `⇧⌘S` y grabación con `⇧⌘R` (`⇧⌘4` y `⇧⌘5` son atajos del sistema).
- Los ajustes se siguen leyendo del mismo `settings.json`.
- Limpieza para el release (fase F5): menos código duplicado y menos deuda técnica, tests más
  enfocados en el comportamiento, y sin restos de Electron en el código, la documentación ni la web.

### Añadido

- Licencia MIT ([LICENSE](LICENSE)) y avisos de terceros ([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)).
- `Masaya.app` con icono en un DMG, firmada y notarizada con el Developer ID de Apple
  (`scripts/bundle-macos.sh` y el workflow **Release**).
- Una ventana por teléfono, varias a la vez, con reconexión automática.
- Conexión por Wi-Fi con un código QR y desconexión desde la lista.
- Captura de pantalla y grabación en MP4 (sin recodificar) o GIF.
- Audio del teléfono.
- Portapapeles de texto compartido entre el Mac y el teléfono.
- Instalar APK arrastrando el archivo a la ventana o desde la barra.
- Panel de ajustes (`⌘,`): calidad, resolución, velocidad de datos, opciones del teléfono, audio y
  portapapeles.
- Idioma cambiable en vivo (español, inglés o el del sistema).
- «Copiar diagnóstico», con versiones, adb, teléfonos y las últimas líneas del log.
- H.265, cuando el Mac lo decodifica por hardware.

### Eliminado

- La app Electron y el intento con Tauri. Solo hay soporte para **macOS 14 o superior en Apple
  Silicon**: en Windows, Linux y Mac Intel la última versión es la
  [v0.3.3](https://github.com/momotombodevs/masaya-mirror/releases/tag/v0.3.3), que no recibe más
  correcciones.
- La búsqueda automática de actualizaciones: por ahora se descargan a mano desde GitHub Releases.

[0.4.0]: https://github.com/momotombodevs/masaya-mirror/compare/v0.3.3...develop
