//! The few messages the core produces itself, in Spanish and English.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    #[default]
    Es,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg<'a> {
    AdbNotFound,
    AdbTimeout,
    AdbUnknown,
    MdnsUnsupported,
    PairFailed,
    ConnectedTo(&'a str),
    ConnectFailed,
    InstallFailed,
    DisconnectedFrom(&'a str),
    ScrcpyMissing(&'a str),
    MirrorStartFailed,
    PairingTimeout,
    PairedPending,
    WifiOnlyDisconnect,
    NotAdb,
}

impl Msg<'_> {
    pub fn text(self, locale: Locale) -> String {
        use Locale::{En, Es};
        match (self, locale) {
            (Self::AdbNotFound, Es) => "ADB no encontrado. Instala platform-tools o define ADB_PATH.".into(),
            (Self::AdbNotFound, En) => "ADB not found. Install platform-tools or set ADB_PATH.".into(),
            (Self::AdbTimeout, Es) => "adb no responde. Vuelve a conectar el teléfono o ejecuta `adb kill-server` y reintenta.".into(),
            (Self::AdbTimeout, En) => "adb is not responding. Reconnect the phone, or run `adb kill-server` and try again.".into(),
            (Self::AdbUnknown, Es) => "No se pudo ejecutar adb.".into(),
            (Self::AdbUnknown, En) => "Could not run adb.".into(),
            (Self::MdnsUnsupported, Es) => "Esta red o esta versión de adb no permite buscar el teléfono. Prueba con otra red Wi-Fi o conéctalo por USB.".into(),
            (Self::MdnsUnsupported, En) => "This network or adb version cannot discover the phone. Try another Wi-Fi network or connect it over USB.".into(),
            (Self::PairFailed, Es) => "No se pudo vincular. Revisa la dirección y el código.".into(),
            (Self::PairFailed, En) => "Could not pair. Check the address and the code.".into(),
            (Self::ConnectedTo(address), Es) => format!("Conectado a {address}."),
            (Self::ConnectedTo(address), En) => format!("Connected to {address}."),
            (Self::ConnectFailed, Es) => "No se pudo conectar. Revisa la dirección y que el teléfono esté en la misma red Wi-Fi.".into(),
            (Self::ConnectFailed, En) => "Could not connect. Check the address and that the phone is on the same Wi-Fi network.".into(),
            (Self::InstallFailed, Es) => "No se pudo instalar el APK.".into(),
            (Self::InstallFailed, En) => "Could not install the APK.".into(),
            (Self::DisconnectedFrom(address), Es) => format!("Desconectado de {address}."),
            (Self::DisconnectedFrom(address), En) => format!("Disconnected from {address}."),
            (Self::ScrcpyMissing(path), Es) => format!("Falta scrcpy-server. Ejecuta `./scripts/setup-scrcpy.sh`. Ruta: {path}"),
            (Self::ScrcpyMissing(path), En) => format!("scrcpy-server is missing. Run `./scripts/setup-scrcpy.sh`. Path: {path}"),
            (Self::MirrorStartFailed, Es) => "No se pudo iniciar la duplicación.".into(),
            (Self::MirrorStartFailed, En) => "Could not start mirroring.".into(),
            (Self::PairingTimeout, Es) => "No se encontró el teléfono. Revisa que esté en la misma red Wi-Fi.".into(),
            (Self::PairingTimeout, En) => "Phone not found. Make sure it's on the same Wi-Fi network.".into(),
            (Self::PairedPending, Es) => "Teléfono vinculado. Aparecerá en la lista en unos segundos.".into(),
            (Self::PairedPending, En) => "Phone paired. It will appear in the list in a few seconds.".into(),
            (Self::WifiOnlyDisconnect, Es) => "Solo se pueden desconectar dispositivos Wi-Fi.".into(),
            (Self::WifiOnlyDisconnect, En) => "Only Wi-Fi devices can be disconnected.".into(),
            (Self::NotAdb, Es) => "El archivo elegido no es adb. Busca el archivo adb en la carpeta platform-tools.".into(),
            (Self::NotAdb, En) => "The file you chose is not adb. Look for the adb file in the platform-tools folder.".into(),
        }
    }
}
