# Plan de la etapa 2: Masaya nativo con NSH

Plan generado el 2026-11-07 tras aceptar [ADR-0004](../adr/0004-app-nativa-con-nsh.md). Estado
(2026-11-30): **F1–F4 hechas; F5 y F6 en curso.**

Meta: paridad con la app Electron en macOS 14+ (Apple Silicon) con ~6× menos memoria y ~4× menos CPU, y
retirar Electron.
Éxito: lista de paridad verificada con S23 + emulador; beta NSH estable antes de publicar la `.app` (F6).
Fuera de alcance: Windows, Linux, iPhone, Mac Intel; zoom web, DevTools, recarga forzada; vibrancy;
recordar posición de ventanas; fallback WebM.

## Fases

| Fase | Resultado                                                                                            | Estado    |
| ---- | ---------------------------------------------------------------------------------------------------- | --------- |
| F1   | Espejo completo en su propia ventana, varios a la vez; cimientos (preferencias, i18n, logs)          | Hecha     |
| F2   | Captura, grabación (MP4 y GIF), portapapeles, APK, audio                                             | Hecha     |
| F3   | Wi-Fi por QR, configurar adb, lista de dispositivos                                                  | Hecha     |
| F4   | Ajustes, idioma en vivo, diagnóstico, H.265                                                          | Hecha     |
| —    | Borrar Electron y Node (antes la última fase; se adelantó al PR 2 del stack y se cerró en F5)        | Hecha     |
| F5   | Calidad para release: interfaz, limpieza de código, deuda técnica, tests, eliminar Electron y legado | En curso  |
| F6   | `.app` firmada y notarizada, DMG, actualizaciones, GitHub Release, beta, aviso a usuarios de v0.3.3  | En curso  |

### F5: calidad para release

Dejar el código estable antes de empaquetarlo:

- **Interfaz:** revisar las pantallas y los textos (es/en) antes de la beta.
- **Limpieza de código:** quitar duplicados, nombres poco claros y comentarios que hablan de la app
  anterior; borrar el andamiaje de benchmark de ADR-0004.
- **Deuda técnica:** quitar migraciones de ajustes de formatos que ya no existen; `settings.json` y sus
  claves siguen siendo compatibles.
- **Tests:** menos y mejores: unir los que se solapan, borrar los que prueban constantes o la librería
  estándar, mantener la cobertura de comportamiento.
- **Electron y legado:** ningún resto en el código, la documentación ni la web; la web pasa a solo
  macOS, con una nota para quien siga en v0.3.3.

Salida: `cargo fmt`, `clippy` y los tests de los dos crates en verde; prueba con el S23 por USB y Wi-Fi.

### F6: `.app` firmada y actualizaciones

`.app` con icono (`build/icon.png` → `.icns`), firmada y notarizada, DMG y GitHub Release desde el
workflow **Release**; un mecanismo de actualización; beta; aviso en la web y en el README para usuarios
de v0.3.3. `security-reviewer` revisa la firma y el actualizador.

- **Hecho:** `scripts/bundle-macos.sh` arma `Masaya.app` (Info.plist, `.icns`, scrcpy-server, licencias),
  la firma con el hardened runtime y entitlements vacíos (ad hoc o con un Developer ID), la notariza y
  grapa, y crea el DMG. El workflow **Release** lo usa: firma y notariza si están los seis secretos, si no
  firma ad hoc y lo dice en el resumen; opcionalmente crea un borrador de GitHub Release. Ver
  [RELEASING.md](../RELEASING.md).
- **Falta el certificado:** la primera firma y notarización reales necesitan la cuenta de Apple Developer
  y el entorno `release` con sus secretos; hasta entonces el camino firmado no se ha probado de punta a punta.
- **Pendiente:** beta con el DMG firmado; aviso a usuarios de v0.3.3. Las actualizaciones siguen siendo
  manuales desde GitHub Releases: un actualizador queda fuera de esta fase.

## Decisiones que siguen vigentes

- **Windows, Linux y Mac Intel:** sin soporte. Esos usuarios se quedan en la app Electron v0.3.3, que no
  recibe más correcciones.
- **Bundle id:** `dev.momotombo.app.masayamirror` (`crates/masaya-nsh/nsh.json`). Al ser distinto del de
  la app Electron, no hay actualización directa desde v0.3.3 y macOS volverá a pedir los permisos.
- **Atajos:** `⇧⌘S` captura y `⇧⌘R` grabar (`⇧⌘4` y `⇧⌘5` son del sistema).
- **Grabación:** si el teléfono gira, se corta y se guarda; al cerrar la ventana grabando, se guarda.
- **Reabrir** un dispositivo abierto enfoca su ventana.
- `release` usa `panic = "unwind"`: un panic en una tarea no cierra la app.

## Ramas y revisiones

Una rama `feature/nsh-<fase>-<slug>` por porción desde `develop`, PRs pequeños. `reviewer` en cada PR;
`security-reviewer` en lo que toca adb, rutas de APK, vinculación, firma y actualizaciones.
