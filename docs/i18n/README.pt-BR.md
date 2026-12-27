<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>Busca de arquivos no disco inteiro em milissegundos, Quick Switch em Abrir/Salvar e IA local offline (<code>macOS 14+</code> · <code>Windows 10/11</code>, MIT).</strong><br>
  <strong>0.79 ms</strong> em 1.67M arquivos · <strong>70.1 MiB</strong> de RAM no macOS / <strong>42.6 MiB</strong> no Windows · <strong>$0</strong> para sempre, zero Electron.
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
  <a href="https://surfire.github.io/Lumen/"><strong>Site oficial</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Documentação Wiki</strong></a> &nbsp;·&nbsp;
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
    <a href="README.es.md">Español</a> ·
    <b>Português</b>
  </sub>
</p>

<p align="center">
  <a href="#demo">Demo 20s</a> ·
  <a href="#quick-start">Início rápido</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#architecture-privacy">Arquitetura e Privacidade</a> ·
  <a href="#workflows">Fluxos de trabalho</a> ·
  <a href="#comparison">Comparação honesta</a> ·
  <a href="#also-from-surfire">Também na Surfire</a>
</p>

> O Spotlight engasga em arquivos recém-criados e ignora iniciais em pinyin ou conteúdo de documentos locais. O Raycast tranca a IA atrás de assinaturas mensais. O Everything só roda no Windows, sem pré-visualização nem RAG offline.
>
> **O Lumen reúne tudo em um launcher nativo em Rust** (instalador de `6.37 MB` no Windows, licença MIT `$0`, zero telemetria). Já usa Raycast ou Alfred? Mantenha-os no `⌘Space` para extensões SaaS e coloque o Lumen no `⌥Space` — ou no toque único da tecla `Win` no Windows.

---

<a id="demo"></a>
## Na prática

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="Captura real: Quick Switch em janelas Abrir/Salvar mudando de pasta sem apagar o nome do arquivo"><br>
      <sub><b>Quick Switch em Abrir/Salvar</b>: Acione dentro do Chrome, mensageiros ou qualquer diálogo Salvar para fixar pastas abertas do Finder/Explorer ou saltar direto para qualquer diretório sem mexer no nome do arquivo.</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="Captura real: tradução de texto selecionado entre aplicativos e substituição no local com Command+Return"><br>
      <sub><b>Seleção entre apps &amp; substituição direta</b>: Captura texto selecionado em apps nativos, navegadores e Electron/VS Code, traduz com <code>tr</code> e substitui no local com <code>⌘↵</code> / <code>Ctrl+↵</code>.</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## Início rápido

Peça para o seu agente de IA configurar tudo para você:

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

Ou instale manualmente (cada release acompanha `SHA256SUMS.txt` para verificação):

### macOS (`macOS 14 Sonoma+` · Universal `arm64` + `x86_64`)

- **Homebrew Cask (recomendado)**:
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **Download direto**: Baixe **`Lumen-macos-universal.dmg`** (ou `.zip`) em [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest) e arraste **`Lumen.app`** para `/Applications`. *(Nota: `v0.12.1+` traz binários universais com foco em Apple Silicon e suporte Intel `x86_64` verificado em CI `macos-15-intel`; `v0.12.0` é apenas `arm64`.)*

> **Correção do Gatekeeper no macOS (importante para `.dmg` direto)**  
> Builds da comunidade ainda não possuem notarização paga da Apple Developer ID, então o macOS pode bloquear a primeira execução após arrastar o app. Rode uma única vez no Terminal:
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> Para preservar permanentemente as permissões de Acessibilidade e pastas entre atualizações automáticas no app, você pode assinar localmente uma vez: `sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows (`Windows 10 / 11 x64` · Edge WebView2 Runtime)

- **Instalador por usuário sem UAC (`6.37 MB`)**: `Lumen-<version>-win64-setup.exe` — instala **sem pedido de administrador / UAC**, com atualizações verificadas por ECDSA P-256, ativação opcional por **toque único na tecla `Win` / `RWin`** (suprime o Menu Iniciar sem quebrar `Win+E/D/L/V/Shift+S/Tab`) e **QuickLook com `Space` no Explorador de Arquivos**.
- **Pacote portátil (`6.67 MB`)**: `Lumen-<version>-win64-portable.zip` — extraia e use; `portable.flag` mantém índice, configurações e modelos dentro de `data/` sem gravar no Registro.

<details>
<summary>Tour inicial de 60 segundos &amp; atalhos principais</summary>

| Tente no Lumen | O que acontece na hora |
| :--- | :--- |
| `Q4 plan pdf`, `nf`, `docment`, `report s:>10mb m:week` | Múltiplas palavras-chave, iniciais camelCase, tolerância a 1 erro de digitação, atualizações incrementais em `0.13–0.29 ms` e filtros `s:` / `m:` / `kind:` / `ext:` submilissegundo |
| `⌘Y` / `Ctrl+Y` ou `Space` | Pré-visualização integrada ou janela flutuante proporcional (Markdown, Word/RTF, Excel multi-abas, código e PDFs com páginas correspondentes destacadas; também funciona com `Space` no Windows Explorer) |
| Chamar dentro de um diálogo Abrir / Salvar | **Quick Switch** fixa pastas abertas do Finder / Explorer ou salta por busca difusa sem apagar o nome do arquivo |
| `ai summarize these files` (compatível com `qa`) | Perguntas e respostas inline com saltos clicáveis `[1] P.12` para a página do PDF; `⌘↵` ou alterações de arquivo/comandos abrem a janela persistente com aprovação via diff |
| Seleção múltipla (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | Envie vários arquivos ou pastas locais direto da lista de resultados para o Assistente de IA como `@filename` |
| Selecionar texto em qualquer app → `tr` → `⌘↵` / `Ctrl+↵` | Tradução em streaming com substituição no lugar (com ações rápidas `⌘1`–`⌘4` na barra vazia) |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | Snippets permanentes (`{{date}}`, `{{clipboard}}`), organização de janelas por orientação da tela, histórico privado da área de transferência e busca offline de imagens |

</details>

---

<a id="benchmarks"></a>
## Benchmarks verificados

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Benchmarks verificados do Lumen: CLI fria 6.00x mais rápida em p95 que Spotlight mdfind, latência de motor de 0.36 ms no macOS / 0.93 ms no Windows em 500k arquivos usando 70.1 / 42.6 MiB de RAM e 0.0% de CPU ociosa">
</picture>
</div>

Seguindo [docs/BENCHMARK.md](../BENCHMARK.md), **os tempos de CLI e os tempos do motor em memória são estritamente separados**: o `lumen query` a frio enfrenta o `mdfind` CLI na mesma camada (`6.00×` mais rápido em p95), enquanto o daemon `lumen serve` e as métricas de `500k` / `1.67M` são reportados em sua própria camada.

<details>
<summary>Ver números exatos e comandos de reprodução local</summary>

### 1. CLI na mesma camada vs. macOS Spotlight ([`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md))
Medido em Apple M5 Max (`128 GiB` de RAM, `macOS 27.0.1`, `150` consultas intercaladas em `50` arquivos verificados do repositório público):

| Motor e camada | p50 | p95 | p99 | Max | Notas |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight (`mdfind` CLI)** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | Linha de base CLI de metadados do SO |
| **Lumen (`lumen query` CLI)** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | CLI a frio na mesma camada (**6.00× mais rápido em p95**) |
| **Lumen (`lumen serve` daemon)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | Daemon JSONL persistente (`10.59 MiB` RSS; reportado à parte) |

### 2. Matriz multiplataforma de baixa RAM `8gb` ([`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md))
`500,000` arquivos sob `LUMEN_RAM_TIER_GIB=8` (teto `NameSoA` de `128 MiB`) com criações, renomeações e exclusões simultâneas (`100%` de recall Top-20):

| Plataforma e CPU | RAM aquecida | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Recall Top-20 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`** (M5 Max perfil `8gb`) | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`** (Ryzen 7 5800X AVX2, `8gb`) | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. Métricas adicionais verificadas por subsistema
- **Disco real `1,667,692` itens**: iniciais em pinyin **0.79 ms**, CJK de 2 caracteres **0.85–0.93 ms**, **144.7 MiB** de RAM.
- **Patch delta incremental ao vivo**: **0.13–0.29 ms** em criações/renomeações/exclusões (`disk_fallbacks == 0`).
- **Bigrama CJK sem reconstrução e filtros SoA**: buscas de conteúdo CJK de 2 caracteres **395×–3,399×** mais rápidas; filtros `s:`/`m:` em **0.282–0.423 ms** p50 sem `stat()` extras.
- **Vetores híbridos quantizados e ociosidade**: **872 B/vetor** (`768d` 1-bit + `i8`, **43.2% menos RAM** vs `f16`, recall Top-10 `>= 98%`); CPU ociosa do `lumen watch` reduzida em **~265×** (**`0.0%`** estável nos dois sistemas, `IDLEW` `491 → 14`).

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## Arquitetura e quatro limites rígidos de privacidade

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Arquitetura Rust compartilhada do Lumen e quatro limites rígidos de privacidade">
</picture>
</div>

1. **Zero telemetria e afinidade com hash**: Sem analytics, contas ou envios em segundo plano. A frequência de uso é armazenada como hashes `SHA-256` irreversíveis — nunca caminhos em texto puro. Requisições de IA só saem da máquina quando você aciona explicitamente `tr` / `ai` para um endpoint configurado por você.
2. **Zero downloads silenciosos da nuvem**: Marcadores apenas online no iCloud Drive e OneDrive (`SF_DATALESS` + `O_NOFOLLOW_ANY` no macOS; `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS` no Windows) são indexados apenas por metadados, sem baixar arquivos.
3. **Bloqueio em campos de senha e área de transferência**: Campos de senha em foco e 5 marcadores de gerenciadores de senha interrompem qualquer leitura imediatamente. O histórico da área de transferência vem **desligado por padrão** nos dois sistemas, ignora pontes de acesso remoto (`rdpclip.exe`, Microsoft Remote Desktop) e mantém a captura rápida de 60 segundos separada do disco.
4. **Permissões mínimas e atualizações assinadas**: Busca, pré-visualizações, snippets, dicionário e conversão de moedas funcionam sem Acessibilidade. Atualizações automáticas validam envelopes `ECDSA P-256 + SHA-256` contra rollback, e `v0.12.1+` adiciona **exportação de diagnóstico anonimizada em 1 clique** (removendo usuário, tokens, buscas e caminhos).

---

<a id="workflows"></a>
## Principais fluxos de trabalho

- **01 · Busca Rust em todo o disco &amp; pré-visualizações universais**: `crates/lumen-domain` combina nomes de arquivos, pinyin, siglas camelCase, erros de 1 caractere, `content_cjk_bigram` e vetores semânticos via RRF sem deixar nomes de pastas soterrarem correspondências de conteúdo. Veja Markdown, Word/RTF, Excel multi-abas, código e PDFs destacados com `⌘Y` / `Ctrl+Y` ou `Space`.
- **02 · Quick Switch em Abrir/Salvar &amp; navegação com `Tab`**: Fixe pastas abertas do Finder/Explorer ou salte direto para qualquer pasta em diálogos Abrir/Salvar preservando o nome do arquivo. Pressione `Tab` em um diretório para navegar por subpastas ou `⌘K` / `Ctrl+K` para Abrir em Ferramentas de IA, Terminal, Copiar Arquivo ou Executar como Administrador (`Ctrl+Shift+Enter` no Windows).
- **03 · Toque duplo modificador, tecla `Win` e atalhos livres (`v0.13.0`)**: A máquina Rust `DoubleTapState` ativa toque duplo no macOS (`Ctrl`/`Option`/`Shift`/`Cmd`) e Windows (`Ctrl`/`Alt`/`Shift`/`Win`), além de `Win`/`RWin` único e atalhos personalizáveis com detecção ao vivo de conflitos.
- **04 · Seleção entre apps, snippets e área de transferência aprimorada (`v0.13.0`)**: Capture texto ou até 32 arquivos (`tr` + `⌘↵`/`Ctrl+↵` para substituir) e modelos (`{{date}}`/`{{clipboard}}`). O histórico aprimorado (`#87` / PR `#98`) inclui atalho dedicado sem prefixo, filtro exato `image`/`图片`, multisseleção `Shift`/`⌘`/`Ctrl` e numerada, edição/mesclagem inline, colagem rica texto+imagem (RTFD/`CF_HTML`), `⌘/Ctrl+↵` colar e voltar, confirmação de exclusão e limpeza por idade×tipo.
- **05 · Personal Agent 2.0, sessões paralelas e HTTP LAN opt-in (`v0.13.0`)**: Respostas `ai`/`qa` com citações clicáveis `[1] file.pdf · P.12` e cartões diff (backup automático). O Windows agora suporta **sessões Agent paralelas** como no macOS. Compatível com **Gemma 2**, **oMLX/Ollama**, **HTTP LAN/privado opt-in** (loopback por padrão, `#93`), `MEMORY.md`, `SKILL.md` e MCP em Rust.
- **06 · Schema v6 para bateria, migração e 8 idiomas (`v0.13.0`)**: `PowerPolicy` + E-core/EcoQoS adia indexação pesada na bateria; Schema v6 (`content_fts` externo, `scope_policy_v7`) elimina texto duplicado com cobertura O(1). Importação Alfred/Raycast sem segredos, `win 21`, moedas offline e 8 idiomas nativos.

---

<a id="comparison"></a>
## Comparação honesta

| Recurso | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **Plataforma** | **macOS 14+ e Win 10/11** | Apenas macOS | macOS + Win (beta/pago) | Apenas macOS | Apenas Windows |
| **Licença e custo** | **MIT · $0 para sempre** | Integrado ao SO | Base grátis / Pro e IA pagos | Powerpack pago | Freeware (fechado) |
| **Velocidade e RAM** | **0.36–0.93 ms** (`42.6–70.1 MiB` @ 500k) | Lento com arquivos novos/CJK | Índice Spotlight/básico | Baseado no Spotlight | **NTFS MFT sub-ms** |
| **Quick Switch Abrir/Salvar** | **Integrado** | Não | Não | Não | Via Listary / terceiros |
| **IA offline / LAN e RAG em PDF** | **Integrado (Gemma 2 / Ollama / LAN)** | Ligado ao SO/nuvem | Assinatura paga ou BYOK | Apenas workflows | Não |
| **Área de transferência rica multisseleção** | **Integrado (Opt-in · RTFD/`CF_HTML`)** | Não | Histórico básico / Pro | Powerpack pago | Não |
| **QuickLook `Space` no Explorer** | **Integrado (Windows)** | Apenas macOS Finder | Não | Não | Requer QuickLook externo |
| **500+ integrações SaaS** | **Não** (MCP e Quicklinks) | Não | **Referência no mercado** | **Workflows extensos** | Não |

**Compromissos e quando escolher outro app:**
- **Se o seu dia a dia depende de centenas de extensões SaaS** (Linear, Jira, Figma, Notion): mantenha o Raycast ou Alfred no `⌘Space` e deixe o Lumen no `⌥Space` trabalhando ao lado.
- **Assinatura no macOS**: Builds comunitários usam assinatura ad-hoc em vez de notarização Apple (`--no-quarantine` ou `xattr` uma vez).
- **Host Linux**: Ainda sem suporte (`macOS 14+` e `Windows 10/11 x64` apenas).

---

<a id="also-from-surfire"></a>
## Também na Surfire

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — Área de trabalho remota sem VPN e segunda tela nativa a 120 Hz sem escurecer o monitor principal (código aberto AGPL-3.0 + MIT Protocol) para **macOS, Windows e Android** (incluindo um Desktop Viewer nativo), com monitores virtuais HiDPI adaptativos, ponte Unicode para IME chinês, desbloqueio biométrico e transporte QUIC/`iroh` P2P + USB-C.

---

## Compilar a partir do código-fonte &amp; Documentação

<details>
<summary>Ver comandos de build, testes e índice da documentação</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **Documentação**: [Arquitetura](../ARCHITECTURE.md) · [Protocolo de Benchmark](../BENCHMARK.md) · [Compatibilidade](../COMPATIBILITY.md) · [Gemma 2 offline](../offline-gemma.md) · [Busca multimodal de imagens](../offline-image-search.md) · [Atualização e rollback](../UPGRADING.md) · [Changelog](../../CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## Licença e aviso de marca registrada

- **Código-fonte**: Distribuído sob a [Licença MIT](../../LICENSE). Desenvolvido de forma independente com inspiração em Tinycast, Oil Find, DigUp e Luminator Index.
- **Nome e ícone oficial**: O nome Lumen e o logotipo oficial do cervo de origami são marcas reservadas da Surfire. A licença MIT não concede direitos de marca. Forks não devem implicar origem ou endosso oficial. (Os ativos oficiais incluem `app/Assets/`, `windows/assets/` e `assets/readme/lumen-logo.png`.)
