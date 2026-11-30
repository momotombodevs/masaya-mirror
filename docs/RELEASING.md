# Publicar una versión

Masaya se distribuye como `Masaya.app` dentro de un DMG, para macOS 14 o superior en Apple Silicon. La
última versión Electron, para macOS, Windows y Linux, es la **v0.3.3**; ya no se publican versiones para
Windows, Linux ni Mac Intel.

`scripts/bundle-macos.sh` arma la app y el DMG, en local y en CI. Sin certificado los firma **ad hoc**
(solo sirven en el Mac que los compiló); con el Developer ID de Apple los firma, notariza y grapa
(*staple*), y cualquier Mac los abre sin avisos.

## Versión

La versión vive en `[workspace.package]` de `Cargo.toml` (por ejemplo `0.4.0`, **sin** prefijo `v`) y la
heredan los dos crates, la `.app` (`CFBundleShortVersionString` y `CFBundleVersion`) y el nombre del DMG.
Un sufijo de prerelease (`0.5.0-beta.1`) se queda en el DMG y se quita en el `Info.plist`, que solo admite
números.

1. En tu rama, sube `version` en `Cargo.toml` y ejecuta `cargo build` para que `Cargo.lock` se actualice.
   En [CHANGELOG.md](../CHANGELOG.md), cambia «sin publicar» por la fecha de la versión.
2. Abre el PR de `develop` hacia `main`. El job **Version is new** de `.github/workflows/rust.yml`
   (`scripts/check-version.sh origin/main`) falla si la versión no es mayor que la de `main` o si ya existe
   el tag `v<versión>`, y también si no puede consultar los tags.

## La app y el DMG en local

```bash
./scripts/bundle-macos.sh --dmg            # release, firma ad hoc
open target/bundle/Masaya.app
```

| Opción              | Qué hace                                                                             |
| ------------------- | ------------------------------------------------------------------------------------ |
| `--release`         | Perfil `release` de cargo (por defecto)                                              |
| `--debug`           | Perfil `debug`, para compilar más rápido                                             |
| `--no-build`        | No compila: usa el binario y el jar que ya están (CI compila antes de cargar secretos) |
| `--sign "<ID>"`     | Firma con esa identidad (`security find-identity -v -p codesigning`)                 |
| `--dmg`             | Además crea `target/bundle/Masaya-<versión>-arm64.dmg` (la app y un enlace a `/Applications`) |
| `--notarize`        | Requiere `--sign`: notariza y grapa la app y, con `--dmg`, el DMG                     |

El script descarga o verifica scrcpy-server (`scripts/setup-scrcpy.sh`), compila `masaya-nsh` con
`--locked` y arma:

```text
target/bundle/Masaya.app/Contents/
  Info.plist                          # dev.momotombo.app.masayamirror, versión, macOS 14, categoría
  MacOS/masaya-nsh
  Resources/Masaya.icns               # de build/icon.png con sips e iconutil, de 16 a 1024 px
  Resources/scrcpy-server/scrcpy-server.jar
  Resources/LICENSE
  Resources/THIRD-PARTY-NOTICES.md
  Resources/es.lproj/InfoPlist.strings
```

La app busca el jar en `MASAYA_SCRCPY_SERVER`, luego en `Contents/Resources/scrcpy-server/` y por último
en el `resources/` del repositorio donde se compiló. NSH no necesita nada más en el bundle: la interfaz
está compilada en el binario (Rust, sin TSX ni assets).

Siempre firma con el *hardened runtime* (`--options runtime`) y
[`build/Masaya.entitlements`](../build/Masaya.entitlements), así la firma ad hoc se comporta en local
igual que la de la release.

### Entitlements

`build/Masaya.entitlements` está **vacío** a propósito. La app no usa el sandbox de la App Store, y fuera
de él nada de lo que hace necesita uno:

- lanzar `adb` (un binario del usuario, no de la app) y hablar con su servidor en `localhost`;
- reproducir audio (sin micrófono ni cámara);
- leer y escribir archivos que el usuario elige.

Con el hardened runtime, el código que se genera en ejecución necesita
`com.apple.security.cs.allow-jit` o `allow-unsigned-executable-memory`. NSH enlaza QuickJS
(`quickjs-jit`) para las apps en TSX, pero Masaya es solo Rust (`AppSource::Rust`) y el compilador JIT
(`quickjs-jit-runtime`) no está en sus dependencias: no hace falta ninguno. Si un día se añade un
entitlement, que sea solo el que falle al probar la app firmada con el hardened runtime.

`Info.plist` lleva una sola descripción de permiso, `NSLocalNetworkUsageDescription` (en inglés, y en
español en `es.lproj`): `adb`, que lanza Masaya, busca y conecta los teléfonos por la red Wi-Fi, y macOS
pide permiso de red local con ese texto.

## Certificado de Apple (una vez)

Hace falta una cuenta del [Apple Developer Program](https://developer.apple.com/programs/) (de pago).

1. **Certificado Developer ID Application.** En Xcode → Settings → Accounts → tu equipo → Manage
   Certificates → `+` → **Developer ID Application**. (O en
   [developer.apple.com/account/resources/certificates](https://developer.apple.com/account/resources/certificates)
   con una CSR de Acceso a Llaveros.) Queda en el llavero `login` con su clave privada.
2. **Exportar el `.p12`.** En Acceso a Llaveros → Mis certificados, clic derecho en «Developer ID
   Application: <nombre> (<TEAMID>)» → Exportar → formato `.p12`, con una contraseña fuerte. Exporta desde
   «Mis certificados» para que incluya la clave privada.
3. **La identidad.** `security find-identity -v -p codesigning` muestra el nombre completo, por ejemplo
   `Developer ID Application: Manuel Duarte (ABCDE12345)`. Lo de los paréntesis es el **Team ID** (también
   en developer.apple.com → Membership).
4. **Contraseña específica para apps.** En [account.apple.com](https://account.apple.com) → Inicio de
   sesión y seguridad → Contraseñas específicas para apps → `+`, nombre «Masaya notarytool». Es la
   contraseña que usa `notarytool`, no la de tu Apple ID.

### Secretos y entorno `release`

El workflow lee cinco secretos. Pueden estar en el repositorio (Settings → Secrets and variables →
Actions), donde ya están desde la app Electron, o en el *environment* `release`, que GitHub crea en la
primera ejecución. Para que solo el workflow **Release** desde `main` y con tu aprobación pueda
usarlos, muévelos al environment:

1. GitHub → Settings → Environments → `release`.
2. **Deployment branches and tags:** «Selected branches and tags» → añade `main`.
3. **Required reviewers:** tú (y quien más pueda publicar). Cada ejecución espera tu aprobación antes de
   compilar y firmar.
4. **Environment secrets:** los cinco de la tabla; después bórralos del repositorio.

| Secreto                       | Valor                                                      |
| ----------------------------- | ---------------------------------------------------------- |
| `MAC_CSC_LINK`                | El `.p12` del Developer ID en base64: `base64 -i Masaya.p12 \| pbcopy` |
| `MAC_CSC_KEY_PASSWORD`        | La contraseña con la que exportaste el `.p12`              |
| `APPLE_ID`                    | El correo de la cuenta de desarrollador                    |
| `APPLE_TEAM_ID`               | El Team ID                                                 |
| `APPLE_APP_SPECIFIC_PASSWORD` | La contraseña específica para apps                         |

La identidad de firma no es un secreto: el workflow toma del `.p12` el certificado «Developer ID
Application» del equipo `APPLE_TEAM_ID` y falla si no lo encuentra.

Borra el `.p12` del disco cuando esté en GitHub. El workflow pide los cinco o ninguno: si falta alguno,
falla en vez de publicar sin firmar. Con el entorno restringido a `main`, el workflow ya no corre desde
otras ramas; para un DMG de prueba desde una rama, usa el script en local.

### Firmar y notarizar en local

```bash
xcrun notarytool store-credentials masaya --apple-id <correo> --team-id <TEAMID>   # pide la contraseña específica
NOTARY_PROFILE=masaya ./scripts/bundle-macos.sh --dmg \
  --sign "Developer ID Application: <nombre> (<TEAMID>)" --notarize
```

Sin `NOTARY_PROFILE`, el script usa `APPLE_ID`, `APPLE_TEAM_ID` y `APPLE_APP_PASSWORD`
(`NOTARY_KEYCHAIN` indica el llavero del perfil si no es el de por defecto). Notariza la app (como zip),
la grapa, arma el DMG con la app ya grapada, firma el DMG, lo notariza y lo grapa. Falla si Apple rechaza
un envío (e imprime el log de `notarytool`), si la firma no es del equipo `APPLE_TEAM_ID` (cuando está
definido) o si Gatekeeper (`spctl`) no acepta la app o el DMG.

Para comprobar el resultado:

```bash
spctl --assess --type execute --verbose=2 target/bundle/Masaya.app   # accepted, source=Notarized Developer ID
xcrun stapler validate target/bundle/Masaya-<versión>-arm64.dmg
```

## Workflow Release

`.github/workflows/release.yml` solo se lanza a mano (Actions → Release → Run workflow), en macOS 15, en
el entorno `release` (espera la aprobación de un revisor). Las acciones van fijadas por SHA y Dependabot
(`.github/dependabot.yml`) propone sus actualizaciones; no hay caché de compilación: cada release se
compila desde cero.

1. Comprueba la versión con `scripts/check-version.sh` (en `main`, que el tag no exista; desde otra rama,
   además, que sea mayor que la de `main`).
2. Compila `masaya-nsh` con `--locked` **antes** de cargar ningún secreto.
3. Con los cinco secretos, importa el `.p12` en un llavero temporal (se bloquea a los 30 minutos y se borra
   al final) y guarda ahí las credenciales de `notarytool` como el perfil `masaya-notary`, así la
   contraseña específica para apps no vuelve a pasar por la línea de comandos. Luego
   `scripts/bundle-macos.sh --release --no-build --dmg --sign "$MACOS_SIGNING_IDENTITY" --notarize`
   arma, firma, comprueba el equipo, notariza, grapa y pasa `spctl`. Sin ningún secreto,
   `--release --no-build --dmg` con firma ad hoc. El resumen del job dice cuál fue, con el tamaño y el
   SHA-256 del DMG.
4. Sube el DMG como artefacto del workflow: `Masaya-<versión>-arm64`, o `Masaya-<versión>-arm64-unsigned`
   si es ad hoc.
5. Con la casilla **draft_release**, y solo desde `main`, otro job (el único con `contents: write`) crea
   un **borrador** de GitHub Release `v<versión>` con el DMG y la sección de esa versión del CHANGELOG.
   Solo con un DMG firmado y notarizado; si no, falla. El tag se crea al publicar el borrador, a mano,
   después de probar el DMG.

## Qué ve quien lo instala

- **Firmado y notarizado:** abre el DMG, arrastra Masaya a Aplicaciones y la abre; macOS solo pregunta la
  primera vez «¿Seguro que quieres abrirla?», como con cualquier app descargada.
- **Ad hoc (sin certificado):** macOS dice que «Masaya» no se puede abrir porque Apple no puede verificar
  que no tenga malware. Para probarla igualmente: Ajustes del Sistema → Privacidad y seguridad → «Abrir
  igualmente», o `xattr -dr com.apple.quarantine /Applications/Masaya.app`. No es para usuarios.

## Icono

`build/icon.png` (1024×1024) es la fuente; `bundle-macos.sh` genera `Masaya.icns` con todos los tamaños.

## scrcpy-server

`resources/scrcpy-server/scrcpy-server.jar` está versionado y se verifica por SHA-256 en
`scripts/setup-scrcpy.sh`, que lo descarga de la release oficial de
[Genymobile/scrcpy](https://github.com/Genymobile/scrcpy/releases). Para actualizarlo:

1. Cambia la versión y el hash por defecto en el script (o pruébalo antes con `SCRCPY_SERVER_VERSION` y
   `SCRCPY_SERVER_SHA256`).
2. Borra el jar actual y ejecuta `./scripts/setup-scrcpy.sh`.
3. Actualiza `SERVER_VERSION` en `crates/masaya-core/src/scrcpy/options.rs`: debe coincidir con el jar.
4. Prueba el espejo con un dispositivo real.

## Usuarios de la versión Electron

El bundle id de la app nativa (`dev.momotombo.app.masayamirror`) es distinto del de Electron
(`com.masaya.app`), así que no hay actualización directa: macOS volverá a pedir los permisos. Antes de publicar la 0.4.0
falta: una beta con el DMG firmado y decidir cómo se avisa a los usuarios de v0.3.3 (la web ya solo
ofrece macOS). Las actualizaciones siguen siendo manuales, desde GitHub Releases.
