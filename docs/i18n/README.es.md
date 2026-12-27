<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Búsqueda de archivos en todo el disco en milisegundos, Quick Switch en Abrir/Guardar e IA local sin conexión (<code>macOS 14+</code> · <code>Windows 10/11</code>, MIT).</strong><br>
  <strong>0.79 ms</strong> en 1.67M archivos · <strong>70.1 MiB</strong> de RAM en macOS / <strong>42.6 MiB</strong> en Windows · <strong>$0</strong> para siempre, sin Electron.
</p>

<p align="center">
  <a href="https://github.com/Surfire/Lumen/releases/latest"><img src="https://img.shields.io/github/v/release/Surfire/Lumen?style=flat-square&color=0284c7&label=Release" alt="Latest Release"></a>
  <a href="https://github.com/Surfire/Lumen/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Surfire/Lumen/ci.yml?branch=main&style=flat-square&label=CI" alt="CI Status"></a>
  <a href="https://github.com/Surfire/Lumen/stargazers"><img src="https://img.shields.io/github/stars/Surfire/Lumen?style=flat-square&color=ef3426&label=Stars" alt="GitHub Stars"></a>
  <img src="https://img.shields.io/badge/Platform-macOS_14%2B_Universal_%7C_Windows_10%2F11_x64-1e293b?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Engine-Rust_%2B_AppKit%2FSwiftUI_%2B_Win32%2FWebView2-0f172a?style=flat-square" alt="Stack">
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/License-MIT-16a34a?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <a href="https://surfire.github.io/Lumen/"><strong>Sitio web</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Documentación Wiki</strong></a> &nbsp;·&nbsp;
  <a href="../../SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>Discussions</strong></a>
</p>

<p align="center">
  <sub>
    <a href="../../README.md">English</a> ·
    <a href="README.zh-CN.md">简体中文</a> ·
    <a href="README.zh-TW.md">繁體中文</a> ·
    <a href="README.ja.md">日本語</a> ·
    <a href="README.ko.md">한국어</a> ·
    <a href="README.de.md">Deutsch</a> ·
    <a href="README.fr.md">Français</a> ·
    <b>Español</b> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">Demo 20s</a> ·
  <a href="#quick-start">Inicio rápido</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#architecture-privacy">Arquitectura y Privacidad</a> ·
  <a href="#workflows">Flujos de trabajo</a> ·
  <a href="#comparison">Comparativa honesta</a> ·
  <a href="#also-from-surfire">También en Surfire</a>
</p>

> Spotlight se retrasa con los archivos recién creados e ignora iniciales pinyin o el contenido de documentos locales. Raycast bloquea la IA tras suscripciones mensuales. Everything solo existe en Windows, sin vista previa de documentos ni RAG sin conexión.
>
> **Lumen los reúne en un lanzador nativo en Rust** (`6.37 MB` de instalador en Windows, licencia MIT `$0`, cero telemetría). ¿Ya usas Raycast o Alfred? Déjalos en `⌘Space` para sus extensiones SaaS y asigna Lumen a `⌥Space`, o a la tecla `Win` individual en Windows.

---

<a id="demo"></a>
## En acción

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="Captura real: Quick Switch en diálogos Abrir/Guardar saltando de carpeta sin alterar el nombre del archivo"><br>
      <sub><b>Quick Switch en Abrir/Guardar</b>: Invócalo dentro de Chrome, mensajería o cualquier panel Guardar para fijar carpetas abiertas de Finder/Explorador o saltar por todo el disco sin tocar el nombre del archivo.</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="Captura real: traducción de texto seleccionado entre aplicaciones y reemplazo directo con Command+Return"><br>
      <sub><b>Paso de selección y reemplazo directo</b>: Captura texto seleccionado en apps nativas, navegadores o Electron/VS Code, escribe <code>tr</code> para traducir y pulsa <code>⌘↵</code> / <code>Ctrl+↵</code> para sustituirlo al instante.</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## Inicio rápido

Pide a tu agente de IA que lo configure por ti:

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

O instálalo manualmente (cada lanzamiento incluye `SHA256SUMS.txt` para verificación):

### macOS (`macOS 14 Sonoma+` · Universal `arm64` + `x86_64`)

- **Homebrew Cask (recomendado)**:
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **Descarga directa**: Descarga **`Lumen-macos-universal.dmg`** (o `.zip`) desde [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) y arrastra **`Lumen.app`** a `/Applications`. *(Nota: `v0.12.1+` ofrece binarios universales con soporte principal en Apple Silicon y compatibilidad Intel `x86_64` verificada en CI `macos-15-intel`; `v0.12.0` es solo `arm64`.)*

> **Solución para Gatekeeper en macOS (importante en descargas directas `.dmg`)**  
> Las compilaciones comunitarias aún no cuentan con notarización de pago de Apple Developer ID, por lo que macOS puede bloquear el primer arranque tras arrastrar la app. Ejecuta una vez en Terminal:
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> Para conservar de forma permanente los permisos de Accesibilidad y carpetas entre actualizaciones automáticas internas, puedes firmar una vez en local: `sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows (`Windows 10 / 11 x64` · Edge WebView2 Runtime)

- **Instalador por usuario sin UAC (`6.37 MB`)**: `Lumen-<version>-win64-setup.exe` — se instala **sin aviso de administrador / UAC**, incluye actualizaciones verificadas por ECDSA P-256, activación opcional con **tecla `Win` / `RWin` única** (suprime el menú Inicio en pulsación breve sin romper `Win+E/D/L/V/Shift+S/Tab`) y **QuickLook con `Space` en el Explorador de archivos** (desactivable).
- **Versión portable (`6.67 MB`)**: `Lumen-<version>-win64-portable.zip` — descomprime y ejecuta; `portable.flag` mantiene índice, ajustes y modelos dentro de `data/` sin escribir en el registro.

<details>
<summary>Recorrido inicial de 60 segundos y atajos principales</summary>

| Prueba en Lumen | Qué hace al instante |
| :--- | :--- |
| `Q4 plan pdf`, `nf`, `docment`, `report s:>10mb m:week` | Múltiples palabras, iniciales camelCase, tolerancia a errores de 1 carácter, parches en vivo de `0.13–0.29 ms` y filtros `s:` / `m:` / `kind:` / `ext:` por debajo del milisegundo |
| `⌘Y` / `Ctrl+Y` o `Space` | Vista previa integrada o ventana flotante autoescalada (Markdown, Word/RTF, Excel multihoja, código y PDF con páginas coincidentes resaltadas; también funciona con `Space` en el Explorador de Windows) |
| Invocar dentro de un diálogo Abrir / Guardar | **Quick Switch** fija las carpetas abiertas en Finder / Explorador o salta a cualquier ruta sin borrar el nombre del archivo a guardar |
| `ai summarize these files` (compatible con `qa`) | Preguntas y respuestas en línea con saltos clicables `[1] P.12` a la página exacta del PDF; `⌘↵` o cualquier edición/comando abre el espacio de IA con tarjetas de aprobación diff |
| Selección múltiple (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | Adjunta múltiples archivos o carpetas locales desde los resultados directo al Asistente de IA como `@filename` |
| Seleccionar texto en cualquier app → `tr` → `⌘↵` / `Ctrl+↵` | Traducción en streaming con reemplazo directo (también compatible con acciones rápidas `⌘1`–`⌘4` en la barra vacía) |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | Fragmentos permanentes (`{{date}}`, `{{clipboard}}`), mosaico de ventanas según orientación, historial privado del portapapeles y búsqueda offline de imágenes |

</details>

---

<a id="benchmarks"></a>
## Benchmarks verificados

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Benchmarks verificados de Lumen: CLI en frío 6.00x más rápida en p95 frente a Spotlight mdfind, latencia del motor de 0.36 ms en macOS / 0.93 ms en Windows para 500k archivos en 70.1 / 42.6 MiB de RAM y 0.0% de CPU en reposo">
</picture>
</div>

Siguiendo [docs/BENCHMARK.md](../BENCHMARK.md), **los tiempos de CLI y del motor en memoria se reportan estrictamente por separado**: `lumen query` en frío compite frente a frente con `mdfind` CLI al mismo nivel (`6.00×` más rápido en p95), mientras que el demonio `lumen serve` y las métricas de `500k` / `1.67M` se publican en su propia capa.

<details>
<summary>Ver cifras exactas y comandos de reproducción local</summary>

### 1. CLI del mismo nivel vs. macOS Spotlight ([`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md))
Medido en Apple M5 Max (`128 GiB` de RAM, `macOS 27.0.1`, `150` consultas intercaladas sobre `50` archivos verificados del repositorio público):

| Motor y capa | p50 | p95 | p99 | Max | Notas |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight (`mdfind` CLI)** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | Línea base CLI de metadatos del SO |
| **Lumen (`lumen query` CLI)** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | CLI en frío del mismo nivel (**6.00× más rápido en p95**) |
| **Lumen (`lumen serve` daemon)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | Demonio JSONL persistente (`10.59 MiB` RSS; reportado aparte) |

### 2. Matriz multiplataforma de baja RAM `8gb` ([`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md))
`500,000` archivos bajo `LUMEN_RAM_TIER_GIB=8` (límite `NameSoA` de `128 MiB`) con creaciones, renombrados y borrados simultáneos (`100%` de recall Top-20):

| Plataforma y CPU | RAM en caliente | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Recall Top-20 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`** (M5 Max perfil `8gb`) | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`** (Ryzen 7 5800X AVX2, `8gb`) | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. Métricas adicionales verificadas por subsistema
- **Disco real `1,667,692` elementos**: iniciales pinyin **0.79 ms**, CJK de 2 caracteres **0.85–0.93 ms**, **144.7 MiB** de RAM.
- **Parche delta incremental en vivo**: **0.13–0.29 ms** al crear/renombrar/eliminar (`disk_fallbacks == 0`).
- **Bigrama CJK sin reconstrucción y filtros SoA**: búsquedas de contenido CJK de 2 caracteres **395×–3,399×** más rápidas; filtros `s:`/`m:` en **0.282–0.423 ms** p50 sin llamadas `stat()` extra.
- **Vectores híbridos cuantizados y reposo**: **872 B/vector** (`768d` 1-bit + `i8`, **43.2% menos RAM** que `f16`, recall Top-10 `>= 98%`); CPU en reposo de `lumen watch` reducida **~265×** (**`0.0%`** estable en ambos SO, `IDLEW` `491 → 14`).

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## Arquitectura y cuatro límites estrictos de privacidad

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Arquitectura Rust compartida de Lumen y cuatro límites estrictos de privacidad">
</picture>
</div>

1. **Cero telemetría y afinidad con hash**: Sin analíticas, cuentas ni envíos en segundo plano. La frecuencia de uso se guarda únicamente como hashes `SHA-256` irreversibles, nunca como rutas en texto plano. Las peticiones de IA solo salen del equipo cuando envías explícitamente `tr` / `ai` hacia el endpoint remoto que configuraste.
2. **Cero descargas silenciosas desde la nube**: Los marcadores solo en línea de iCloud Drive y OneDrive (`SF_DATALESS` + `O_NOFOLLOW_ANY` en macOS; `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` en Windows) se indexan exclusivamente por metadatos sin iniciar descargas.
3. **Protección de contraseñas y portapapeles**: Los campos de contraseña activos y 5 identificadores de gestores de contraseñas abortan la captura de inmediato. El historial del portapapeles está **desactivado por defecto** en ambos sistemas, omite puentes de escritorio remoto (`rdpclip.exe`, Microsoft Remote Desktop) y separa la captura efímera de 60 segundos del almacenamiento en disco.
4. **Permisos mínimos y actualizaciones firmadas**: Búsqueda, vistas previas, fragmentos, diccionario y conversión de divisas funcionan sin Accesibilidad. Las actualizaciones verifican sobres `ECDSA P-256 + SHA-256` con protección anti-rollback, y `v0.12.1+` incorpora la **exportación de diagnóstico anonimizada en un clic** (eliminando usuarios, tokens, búsquedas y rutas).

---

<a id="workflows"></a>
## Flujos de trabajo principales

- **01 · Búsqueda global en Rust y vistas previas universales**: `crates/lumen-domain` combina nombres de archivo, pinyin, siglas camelCase, errores de 1 carácter, `content_cjk_bigram` y vectores semánticos mediante RRF sin dejar que nombres de carpetas entierren aciertos de contenido. Previsualiza Markdown, Word/RTF, Excel multihoja, código y PDFs resaltados con `⌘Y` / `Ctrl+Y` o `Space`.
- **02 · Quick Switch en Abrir/Guardar y navegación con `Tab`**: Fija carpetas abiertas en Finder/Explorador o salta a cualquier ruta dentro de diálogos Abrir/Guardar manteniendo intacto el nombre del archivo. Pulsa `Tab` sobre una carpeta para explorar subdirectorios o `⌘K` / `Ctrl+K` para Abrir en Herramientas IA, Terminal, Copiar archivo o Ejecutar como administrador (`Ctrl+Shift+Enter` en Windows).
- **03 · Doble pulsación modificadora, tecla `Win` y atajos libres (`v0.13.0`)**: La máquina Rust `DoubleTapState` habilita doble toque en macOS (`Ctrl`/`Option`/`Shift`/`Cmd`) y Windows (`Ctrl`/`Alt`/`Shift`/`Win`), además de `Win`/`RWin` único y atajos personalizables con detección de conflictos en vivo.
- **04 · Selección entre apps, fragmentos y portapapeles mejorado (`v0.13.0`)**: Captura texto o hasta 32 archivos (`tr` + `⌘↵`/`Ctrl+↵` para reemplazar) y plantillas (`{{date}}`/`{{clipboard}}`). El historial mejorado (`#87` / PR `#98`) añade atajo dedicado sin prefijo, filtro exacto `image`/`图片`, multiselección `Shift`/`⌘`/`Ctrl` y numerada, edición/fusión en línea, pegado enriquecido texto+imagen (RTFD/`CF_HTML`), `⌘/Ctrl+↵` pegar y volver, confirmación de borrado y limpieza por edad×tipo.
- **05 · Personal Agent 2.0, sesiones paralelas y HTTP LAN opt-in (`v0.13.0`)**: Respuestas `ai`/`qa` con citas clicables `[1] file.pdf · P.12` y tarjetas diff (copia automática). Windows ahora admite **sesiones Agent paralelas** como macOS. Compatible con **Gemma 2**, **oMLX/Ollama**, **HTTP LAN/privado opt-in** (loopback por defecto, `#93`), `MEMORY.md`, `SKILL.md` y MCP en Rust.
- **06 · Schema v6 para batería, migración y 8 idiomas (`v0.13.0`)**: `PowerPolicy` + E-core/EcoQoS pospone la indexación pesada con batería; Schema v6 (`content_fts` externo, `scope_policy_v7`) elimina texto duplicado con cobertura O(1). Importación Alfred/Raycast sin secretos, `win 21`, divisas offline y 8 idiomas nativos.

---

<a id="comparison"></a>
## Comparativa honesta

| Capacidad | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Plataforma** | **macOS 14+ y Win 10/11** | Solo macOS | macOS + Win (beta/pago) | Solo macOS | Solo Windows |
| **Licencia y coste** | **MIT · $0 siempre** | Integrado en el SO | Base gratis / Pro e IA de pago | Powerpack de pago | Freeware (cerrado) |
| **Velocidad y RAM** | **0.36–0.93 ms** (`42.6–70.1 MiB` @ 500k) | Lento con archivos nuevos/CJK | Índice Spotlight/básico | Basado en Spotlight | **NTFS MFT sub-ms** |
| **Quick Switch Abrir/Guardar** | **Integrado** | No | No | No | Con Listary / terceros |
| **IA offline / LAN y RAG en PDF** | **Integrado (Gemma 2 / Ollama / LAN)** | Ligado al SO/nube | Suscripción o BYOK | Solo workflows | No |
| **Portapapeles multiselección enriquecido** | **Integrado (Opt-in · RTFD/`CF_HTML`)** | No | Historial básico / Pro | Powerpack de pago | No |
| **QuickLook `Space` en Explorador** | **Integrado (Windows)** | Solo Finder en macOS | No | No | Requiere QuickLook externo |
| **500+ integraciones SaaS** | **No** (MCP y Quicklinks) | No | **Referente del sector** | **Amplios workflows** | No |

**Compromisos y cuándo elegir otra herramienta:**
- **Si tu trabajo diario gira en torno a cientos de extensiones SaaS** (Linear, Jira, Figma, Notion): deja Raycast o Alfred en `⌘Space` y asigna Lumen a `⌥Space` para archivos, Quick Switch y RAG local.
- **Firma en macOS**: Las builds comunitarias tienen firma ad-hoc en lugar de notarización Apple (`--no-quarantine` o `xattr` una sola vez).
- **Host Linux**: Sin soporte todavía (`macOS 14+` y `Windows 10/11 x64` únicamente).

---

<a id="also-from-surfire"></a>
## También en Surfire

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — Escritorio remoto sin VPN y segunda pantalla nativa a 120 Hz sin apagar la pantalla principal (código abierto AGPL-3.0 + MIT Protocol) para **macOS, Windows y Android** (incluido un Desktop Viewer nativo), con pantallas virtuales HiDPI adaptativas, puente Unicode para IME chino, desbloqueo biométrico y transporte QUIC/`iroh` P2P + USB-C.

---

## Compilar desde el código fuente y documentación

<details>
<summary>Ver comandos de compilación, pruebas e índice documental</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **Documentación**: [Arquitectura](../ARCHITECTURE.md) · [Protocolo de Benchmarks](../BENCHMARK.md) · [Compatibilidad](../COMPATIBILITY.md) · [Gemma 2 sin conexión](../offline-gemma.md) · [Búsqueda multimodal de imágenes](../offline-image-search.md) · [Actualización y rollback](../UPGRADING.md) · [Changelog](../../CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## Licencia y aviso de marca

- **Código fuente**: Publicado bajo la [Licencia MIT](../../LICENSE). Construido de forma independiente con inspiración en Tinycast, Oil Find, DigUp y Luminator Index.
- **Nombre e icono oficial**: El nombre Lumen y el logotipo oficial del ciervo de origami son marcas reservadas de Surfire. La licencia MIT no otorga derechos de marca. Las bifurcaciones no deben implicar origen ni respaldo oficial. (Los recursos oficiales incluyen `app/Assets/`, `windows/assets/` y `assets/readme/lumen-logo.png`.)
