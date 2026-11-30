# Avisos de terceros

Masaya se publica bajo la licencia MIT (ver [LICENSE](LICENSE)). Incluye o usa estas obras de terceros,
cada una bajo su propia licencia.

## scrcpy-server

`resources/scrcpy-server/scrcpy-server.jar` es el servidor de [scrcpy](https://github.com/Genymobile/scrcpy)
3.3.3, sin modificar. La app lo copia al teléfono para capturar la pantalla y el audio y recibir el
control.

- Copyright (C) 2018 Genymobile
- Copyright (C) 2018-2025 Romain Vimont

Licencia Apache 2.0: <https://www.apache.org/licenses/LICENSE-2.0>. El texto completo está en el
repositorio de scrcpy.

## Fuentes del sitio web

`docs/fonts/` contiene subconjuntos latinos de Instrument Sans (Copyright 2022 The Instrument Sans Project
Authors) y Geist Mono (Copyright 2024 The Geist Project Authors), ambas bajo la SIL Open Font License 1.1
(<https://openfontlicense.org>).

## Crates de Rust

Las dependencias de Rust que se compilan dentro de la app están listadas en `Cargo.lock`. Son en su
mayoría MIT o Apache-2.0 (por ejemplo, NSH, objc2 y Tokio); cada una incluye su licencia en su paquete
de crates.io.
