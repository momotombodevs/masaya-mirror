# Arquitectura

Masaya es una app nativa de macOS (14 o superior, Apple Silicon) escrita solo en Rust. La interfaz usa
[NSH](https://crates.io/crates/nsh-core) 0.4.0; el video se decodifica por hardware con VideoToolbox y se
dibuja en un `AVSampleBufferDisplayLayer`, sin pasar por la interfaz. Por qué, en
[Decisiones](#decisiones).

## Vista general

```mermaid
flowchart LR
  subgraph Device[Dispositivo Android]
    S[scrcpy-server]
  end
  subgraph Core[masaya-core]
    A[adb: cli + protocolo]
    SC[scrcpy: sesión, streams, control]
  end
  subgraph App[masaya-nsh]
    UI[Pantallas NSH: lista, Wi-Fi, espejo y ajustes]
    SET[SettingsHub: settings.json]
    P[pump: tarea tokio]
    V[Vista nativa del espejo]
    R[Captura y grabación: PNG, MP4, GIF]
    AU[Audio: AVSampleBufferAudioRenderer]
    I[Entrada: mouse, teclado y portapapeles]
  end
  A -- adb devices --> Device
  SC -- adb + sockets --> S
  UI --> SC
  SET -- opciones de la sesión --> SC
  SC -- paquetes H.264 o H.265 --> P -- Registry / FrameSink --> V
  P -- Registry --> R
  SC -- PCM --> AU
  I -- canal ordenado --> SC
```

| Crate         | Responsabilidad                                                                          | Compila en      |
| ------------- | ---------------------------------------------------------------------------------------- | --------------- |
| `masaya-core` | Encontrar `adb`, listar dispositivos, protocolo scrcpy (sesión, video, audio, control)   | Cualquier sistema |
| `masaya-nsh`  | Pantallas, vista nativa del espejo, traducir mouse y teclado, H.264 y H.265 a formato de macOS | Solo macOS      |

El core no depende de la interfaz, así que CI lo prueba en Linux. En la app, las reglas viven en módulos
puros (`state`, `input`, `mirror::codec`) sin tipos de NSH ni AppKit, y se prueban con tests unitarios; las
pantallas reciben un `DeviceSource`, que en los tests es un falso.

## Flujos

### Listar dispositivos

`DevicesStore` (`store.rs`) pertenece a la ventana, no a la pantalla: ejecuta `adb devices -l` cada 2 s y
`masaya_core::adb::device` convierte la salida en dispositivos. Volver del espejo conserva la lista. La
pantalla (`screens/devices.rs`) muestra carga, vacío, error (con Reintentar) y los teléfonos con su estado y
qué hacer si no se pueden abrir.

`masaya_core::adb::path` busca `adb` en `ADB_PATH`, el SDK de Android (`ANDROID_HOME`, `ANDROID_SDK_ROOT`),
las rutas habituales y el `PATH`.

### Conectar por Wi-Fi

`Dispositivo › Conectar por Wi-Fi…` (`⇧⌘W`) o el botón de la lista abren el panel de `screens/wifi.rs`
sobre la lista. Al pulsar «Mostrar código QR»:

1. `masaya_core::adb::pairing::PairingCode` crea un nombre `masaya-xxxxxx` y una contraseña de 12
   caracteres con `arc4random_uniform`. La contraseña es el código de vinculación y nunca se escribe
   en el log.
2. `macos::qr` pide el QR de `WIFI:T:ADB;S:<nombre>;P:<contraseña>;;` a `CIQRCodeGenerator` de Core
   Image y `qr::QrModules` lo dibuja como SVG, negro sobre blanco con cualquier tema.
3. `pairing::pair_by_qr` comprueba `adb mdns check` y consulta `adb mdns services` cada 1,5 s,
   hasta 120 s, buscando el servicio de vinculación con ese nombre. Luego ejecuta `adb pair`, espera
   hasta 15 s el servicio de conexión del mismo host y ejecuta `adb connect`. Si el teléfono no lo
   anuncia a tiempo, la vinculación queda hecha y el teléfono aparece solo en la lista.

Cancelar o cerrar el panel aborta la tarea. Las filas con id `host:puerto` muestran «Wi-Fi» y un botón
Desconectar (`adb disconnect`, que el core solo acepta para esos ids).

Si falta adb, la lista ofrece descargar platform-tools, elegir un adb (se comprueba con `adb version`
y se guarda en `adbPath` de `settings.json`) o reintentar. `AdbSource` usa ese adb al arrancar.

### Ajustes, idioma y diagnóstico

`⌘,` («Ajustes…» en el menú Masaya) o el engranaje de la barra abren el panel de `screens/settings.rs`
sobre el video de esa ventana, que deja de recibir el teclado mientras se ve. Cada cambio se guarda al
momento con `SettingsHub::change`, que devuelve el antes y el después leídos bajo el mismo candado: si
cambió algo que scrcpy lee al arrancar (resolución, velocidad, códec, audio, portapapeles), el espejo se
reconecta. «Mostrar toques» y «Mantener pantalla encendida» se leen y escriben en el teléfono por adb.

Al cambiar el idioma, los observadores de `SettingsHub` corren antes que los suscriptores: el idioma de
la app ya es el nuevo cuando las ventanas redibujan las partes con texto (`screens::ui::live_locale`). El
video no se reconstruye, y el menú se vuelve a armar.

«Copiar diagnóstico» arma el informe de `diagnostics.rs` (en inglés, con `$HOME` oculto): versiones,
adb, teléfonos y las últimas 200 líneas de `nsh.log`.

### Abrir un espejo

1. `screens/mirror.rs` arranca la sesión: `masaya_core::scrcpy::session` sube `scrcpy-server.jar`
   (`mirror::server` lo busca en `MASAYA_SCRCPY_SERVER`, en `Resources` del bundle o en `resources/` del
   repositorio), lo lanza y conecta los sockets.
2. `mirror::pump` corre en un worker de tokio y pasa cada paquete al `Registry` (`mirror::sink`) bajo la clave
   de la sesión. Guarda la última configuración del códec, así una vista que llega tarde puede decodificar.
3. La vista nativa `masaya.mirror` (`macos/mirror_view.rs`) registra su `FrameSink` (`macos/layer_sink.rs`); `mirror::codec` convierte
   Annex-B en unidades con su longitud delante (AVCC / HVCC) y la capa lo decodifica y lo dibuja en cuanto
   llega, manteniendo la proporción.

### H.264 y H.265

El ajuste `mirror.videoCodec` elige el códec. `source.rs` pide H.265 solo si este Mac lo decodifica por
hardware (`mirror::codec::hevc_supported`, `VTIsHardwareDecodeSupported`); si no, pide H.264, lo anota una
vez en el log y deja el ajuste guardado como estaba. El códec que llega no se adivina por los bytes: la
cabecera del socket de video lo dice, `mirror::pump` lo une a cada configuración (`CodecConfig`) y la vista,
las capturas, los GIF y las grabaciones crean su formato a partir de ella (`macos::sample::VideoFormat`: SPS
y PPS en H.264; VPS, SPS y PPS en H.265). El MP4 guarda H.265 como `hvc1`, que es lo que reproduce QuickTime.

### Audio

Con el ajuste `audio` activo, scrcpy envía PCM sin comprimir (`audio_codec=raw`: 48 kHz, 16 bits,
estéreo): no hay retardo de codificador ni nada que decodificar, a cambio de ~1,5 Mbit/s junto a los 16 del
video. Si el teléfono no puede dar audio (Android 10 o anterior, o falla la captura), el espejo sigue sin él.
`mirror::audio::pump` lee los paquetes en un worker de tokio y `macos::audio_player` los reproduce en un hilo
propio con `AVSampleBufferAudioRenderer` y `AVSampleBufferRenderSynchronizer`. `mirror::audio::Timeline` pone
cada paquete justo detrás del anterior, unos 40 ms por delante del reloj (más si la red se atasca, y vuelve a bajar cuando se estabiliza), y descarta
lo encolado si pasa de 250 ms. Los errores de audio se registran y nunca detienen el video; el audio se
detiene con la sesión.

Si la app muere de golpe, el servidor de scrcpy puede seguir vivo en el teléfono. `mirror::leftovers`
anota cada sesión (scid, teléfono y proceso dueño) en `scrcpy-servers.tsv`, junto a `settings.json`;
al abrir el siguiente espejo de ese teléfono mata los servidores cuyo proceso dueño ya no existe. Nunca
toca los de otra copia de la app que siga abierta.

Un paquete malformado del teléfono es un error, nunca un panic. Aun así, `release` usa `panic = "unwind"` para
que un panic en una tarea no cierre la app.

### Control

`macos/input_view.rs` lee los eventos de AppKit y `input` los traduce a mensajes scrcpy: clic izquierdo es el
dedo, derecho es Atrás y central es Inicio; la rueda y el trackpad se convierten en muescas
(`input::scroll`); `input::mapping` lleva el punto de la vista a la pantalla del teléfono teniendo en cuenta
las bandas del letterbox. El texto pasa por `NSTextInputClient`, así llegan acentos y métodos de entrada.

`mirror::control` envía los mensajes por **un solo canal por sesión** y una tarea los manda de uno en uno,
para que un movimiento posterior no adelante a una pulsación anterior. Al perder el foco se levanta el dedo y
se sueltan las teclas.

### Captura y grabación

La vista decodifica dentro de AVFoundation y no devuelve los cuadros, así que la captura y la grabación
leen el mismo stream por su cuenta. `mirror::gop` guarda los paquetes desde el último keyframe: un cuadro
intermedio solo decodifica desde ahí. `macos::sample` convierte la configuración del códec y cada paquete
en objetos de CoreMedia, el punto de partida de la vista, las capturas y el MP4.

- **Captura** (`⇧⌘S`, `screens/capture.rs`): VideoToolbox decodifica hasta el último cuadro en un
  `CVPixelBuffer` BGRA y ImageIO lo escribe como PNG al tamaño del stream, sin los círculos de clics
  (`macos::frames`). El ajuste `captureAction` decide si se muestra, se copia o se guarda.
- **Grabación** (`⇧⌘R`, `screens/recording.rs`): un `Recorder` es otro sink del `Registry` y escribe
  en su propio hilo, así nunca retrasa el espejo (`macos::recorder`).
  - **MP4** (`macos::mp4`): `AVAssetWriter` en passthrough, sin recodificar, con los tiempos del
    teléfono. Empieza en el keyframe anterior a la pulsación y la lista de edición oculta lo previo.
  - **GIF** (`macos::gif`): VideoToolbox decodifica a 480 px como mucho en el lado largo, se guarda un
    cuadro cada 100 ms e ImageIO escribe el GIF al detener.
- La grabación se escribe en un archivo temporal (`masaya-recording-*` en la carpeta temporal del
  sistema, `tempfiles`) y se mueve a donde elige el usuario; si no se guarda, se borra, y al arrancar se
  limpian los que dejó otra ejecución. Las llamadas a AVFoundation pasan por `macos::coremedia::objc_try`:
  una excepción de Objective-C es un error, no cierra la app. Se corta y se guarda si el teléfono gira, si llega al límite de tamaño, si se
  cae el stream o si se cierra la ventana.

### Portapapeles e instalar APK

`clipboard.rs` mantiene iguales los portapapeles de texto del Mac y del teléfono (con el ajuste
`clipboardSync`): el teléfono avisa de lo que copia y el texto del Mac va al teléfono al empezar la sesión,
al enfocar la ventana y justo antes de pegar. Su contenido nunca se escribe en el log.

Un `.apk` soltado sobre el espejo o elegido en la barra pasa por `apk::check` antes de que adb lo vea, y
se instala con `adb install -r -t`.

## Límites de confianza

Lo que llega del teléfono (video, mensajes del dispositivo) no es de confianza: el core y `mirror::codec`
validan longitudes y formatos y devuelven errores. `masaya_core::scrcpy::validate` comprueba los rangos de
opciones y mensajes de control antes de convertirlos en bytes. `adb` se lanza directamente, sin un shell local de por medio.

## Decisiones

- **App nativa en vez de Electron (2026-11-07).** Medido con un S23 Ultra por USB, el mismo stream
  (H.264 a 1920 px, 16 Mbit/s) y el mismo input sintético: NSH iguala la latencia de Electron (input →
  paquete de video p50 49–55 ms frente a 56–57 ms) y su fluidez (~116 fps del teléfono), con unas 6 veces
  menos memoria (77–87 MB frente a 457–568 MB) y unas 4 veces menos CPU arrastrando (9 % frente a
  34–36 %). El precio: solo macOS 14+ en Apple Silicon, y cada sistema necesitaría su propia vista de
  video, porque AVFoundation no es portable. La última versión Electron, para Windows, Linux y Mac Intel,
  es la v0.3.3, sin más correcciones.
- **Sin App Nap mientras hay espejo.** Con la ventana tapada, macOS frenaba el proceso a los ~40 s: el
  input llegaba a ráfagas y el teléfono bajaba de ~118 a ~50 fps. La vista del espejo mantiene una
  actividad `LatencyCritical` de `NSProcessInfo` mientras existe (`NoNap` en `macos/mirror_view.rs`).
  Cualquier vista que trabaje en tiempo real tiene que hacer lo mismo.
- **Bundle id propio** (`dev.momotombo.app.masayamirror`, en `crates/masaya-nsh/nsh.json`): distinto del
  de Electron, así que no hay actualización directa desde v0.3.3 ([RELEASING.md](RELEASING.md)).
- **Atajos:** `⇧⌘S` captura y `⇧⌘R` graba, porque `⇧⌘4` y `⇧⌘5` son del sistema.
- **Grabación:** si el teléfono gira, se corta y se guarda; al cerrar la ventana grabando, se guarda.
