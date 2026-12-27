<p align="center">
  <img src="../../assets/readme/lumen-logo.png" width="68" alt="Lumen Logo">
</p>

<h1 align="center">Lumen</h1>

<p align="center">
  <strong>밀리초 단위 전체 디스크 파일 검색, 열기/저장 대화상자 빠른 전환 &amp; 오프라인 로컬 AI (<code>macOS 14+</code> · <code>Windows 10/11</code>, MIT).</strong><br>
  1.67M 실제 파일 <strong>0.79 ms</strong> · 메모리 macOS <strong>70.1 MiB</strong> / Windows <strong>42.6 MiB</strong> · 평생 <strong>$0</strong>, Electron 제로.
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
  <a href="https://surfire.github.io/Lumen/"><strong>공식 웹사이트</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/wiki"><strong>Wiki 문서</strong></a> &nbsp;·&nbsp;
  <a href="../../SKILL.md"><strong>SKILL.md</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/releases"><strong>Releases</strong></a> &nbsp;·&nbsp;
  <a href="https://github.com/Surfire/Lumen/discussions"><strong>커뮤니티 토론</strong></a>
</p>

<p align="center">
  <sub>
    <a href="../../README.md">English</a> ·
    <a href="README.zh-CN.md">简体中文</a> ·
    <a href="README.zh-TW.md">繁體中文</a> ·
    <a href="README.ja.md">日本語</a> ·
    <b>한국어</b> ·
    <a href="README.de.md">Deutsch</a> ·
    <a href="README.fr.md">Français</a> ·
    <a href="README.es.md">Español</a> ·
    <a href="README.pt-BR.md">Português</a>
  </sub>
</p>

<p align="center">
  <a href="#demo">20초 데모</a> ·
  <a href="#quick-start">빠른 시작</a> ·
  <a href="#benchmarks">실측 벤치마크</a> ·
  <a href="#architecture-privacy">아키텍처 &amp; 프라이버시</a> ·
  <a href="#workflows">핵심 워크플로</a> ·
  <a href="#comparison">솔직한 비교</a> ·
  <a href="#also-from-surfire">Surfire 다른 프로젝트</a>
</p>

> Spotlight는 방금 만든 파일을 놓치기 일쑤이고 로컬 문서 본문이나 병음 이니셜을 읽지 못합니다. Raycast는 AI 기능을 월간 유료 구독 뒤에 잠갔습니다. Everything은 Windows 전용이며 문서 미리보기와 오프라인 RAG가 없습니다.
>
> **Lumen은 이 기능들을 하나의 네이티브 Rust 런처에 담았습니다** (Windows 설치 파일 `6.37 MB`, MIT `$0`, 텔레메트리 제로). 이미 Raycast나 Alfred를 쓰고 계시다면 지울 필요가 없습니다. SaaS 플러그인은 `⌘Space`에 그대로 두고 Lumen을 `⌥Space`(또는 Windows 단독 `Win` 키)에 바인딩해 함께 사용할 수 있습니다.

---

<a id="demo"></a>
## 실제 구동 데모

<table>
  <tr>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-quick-switch.gif" width="100%" alt="실제 화면 녹화: 열기/저장 대화상자 Quick Switch로 파일명을 유지한 채 폴더 즉시 전환"><br>
      <sub><b>열기/저장 대화상자 Quick Switch</b>: Chrome, 메신저 또는 모든 저장 패널 안에서 호출해 열린 Finder/탐색기 폴더를 고정하거나 전체 디스크에서 퍼지 점프합니다. 입력해 둔 저장 파일명은 그대로 유지됩니다.</sub>
    </td>
    <td width="50%" align="center">
      <img src="../../assets/readme/demo-selection-context.gif" width="100%" alt="실제 화면 녹화: 앱 간 선택 텍스트 번역 및 Command+Return 제자리 치환"><br>
      <sub><b>선택 텍스트 연동 &amp; 제자리 치환</b>: 네이티브 앱, 브라우저, Electron/VS Code에서 선택한 문장을 가져와 <code>tr</code>로 번역하고 <code>⌘↵</code> / <code>Ctrl+↵</code>로 바로 바꿔 넣습니다.</sub>
    </td>
  </tr>
</table>

---

<a id="quick-start"></a>
## 빠른 시작

AI 코딩 에이전트에게 아래 한 줄로 설치를 맡길 수 있습니다:

```text
Read https://surfire.github.io/Lumen/SKILL.md and set up Lumen on this machine.
```

직접 설치하려면(모든 릴리스에 검증용 `SHA256SUMS.txt` 포함):

### macOS (`macOS 14 Sonoma+` · Universal `arm64` + `x86_64`)

- **Homebrew Cask (권장)**:
  ```sh
  brew install --cask --no-quarantine surfire/tap/lumen
  ```
- **직접 다운로드**: [GitHub Releases](https://github.com/Surfire/Lumen/releases/latest)에서 **`Lumen-macos-universal.dmg`**(또는 `.zip`)를 내려받아 **`Lumen.app`**을 `/Applications`로 드래그하세요. *(참고: `v0.12.1+`는 Apple Silicon 주력 + `macos-15-intel` CI 검증 Intel `x86_64` 지원 Universal 빌드를 제공하며, `v0.12.0`은 `arm64` 전용입니다.)*

> **macOS Gatekeeper 해결 방법 (직접 `.dmg` 다운로드 시 필수 확인)**  
> 커뮤니티 빌드는 유료 Apple Developer ID 공증이 없으므로 수동 드래그 후 첫 실행이 차단될 수 있습니다. 터미널에서 한 번만 실행하세요:
> ```sh
> xattr -dr com.apple.quarantine "/Applications/Lumen.app"
> ```
> 앱 내 자동 업데이트 이후에도 손쉬운 사용 및 폴더 권한을 영구 유지하려면 로컬 서명 스크립트를 한 번 실행할 수 있습니다: `sh scripts/setup-local-signing.sh /Applications/Lumen.app`

### Windows (`Windows 10 / 11 x64` · Edge WebView2 Runtime)

- **무권한 사용자 설치 파일 (`6.37 MB`)**: `Lumen-<version>-win64-setup.exe` — **관리자 UAC 창 없이** 설치되며 ECDSA P-256 서명 검증 자동 업데이트, 선택형 **단독 `Win` / `RWin` 키 호출**(시작 메뉴를 띄우지 않고 `Win+E/D/L/V/Shift+S/Tab` 조합은 그대로 유지), 켜고 끌 수 있는 **파일 탐색기 `Space` QuickLook**을 제공합니다.
- **무설치 포터블 압축판 (`6.67 MB`)**: `Lumen-<version>-win64-portable.zip` — 압축만 풀면 실행되며 `portable.flag`로 인덱스·설정·모델을 로컬 `data/` 폴더에만 저장해 레지스트리를 건드리지 않습니다.

<details>
<summary>첫 실행 60초 둘러보기 &amp; 핵심 단축키</summary>

| Lumen에서 이렇게 입력해 보세요 | 즉시 실행되는 동작 |
| :--- | :--- |
| `Q4 plan pdf`, `nf`, `docment`, `report s:>10mb m:week` | 다중 키워드, 카멜케이스 약어, 1글자 오타 허용, `0.13–0.29 ms` 실시간 인덱스 패치 및 서브밀리초 `s:` / `m:` / `kind:` / `ext:` 필터 |
| `⌘Y` / `Ctrl+Y` 또는 `Space` | 인라인 미리보기 또는 비율 자동 맞춤 플로팅 뷰어(Markdown, Word/RTF, 다중 시트 Excel, 코드, 일치 페이지가 하이라이트되는 PDF — Windows 탐색기에서도 `Space`로 동작) |
| 열기 / 저장 대화상자 안에서 호출 | **Quick Switch**가 열린 Finder / 탐색기 경로를 고정하거나 저장 파일명을 건드리지 않고 폴더를 점프 |
| `ai summarize these files` (`qa` 호환) | 클릭 가능한 `[1] P.12` PDF 페이지 점프가 포함된 인라인 Q&amp;A; `⌘↵`나 파일 수정/셸 실행 시 Diff 승인 카드로 전환 |
| 검색 결과 다중 선택 (`⇧↓` / `Ctrl+Click`) → `⇧⌘A` / `Ctrl+Shift+A` | 검색 결과에서 로컬 파일·폴더 여러 개를 골라 `@filename` 컨텍스트로 AI 어시스턴트 창에 바로 전달 |
| 아무 앱에서 텍스트 선택 → `tr` → `⌘↵` / `Ctrl+↵` | 스트리밍 번역 후 편집 가능한 텍스트 제자리 치환 (빈 검색창의 `⌘1`–`⌘4` 빠른 실행 지원) |
| `ribao` / `sig` / `win 21` / `cb` / `img sailboat` | 영구 스니펫(`{{date}}`, `{{clipboard}}`), 가로/세로 방향 인식 창 타일링, 프라이빗 클립보드 기록, 오프라인 이미지 검색 |

</details>

---

<a id="benchmarks"></a>
## 실측 벤치마크

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/benchmark-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/benchmark-light.svg">
  <img src="../assets/benchmark-light.svg" width="920" alt="Lumen 실측 벤치마크: 동계층 Cold CLI 기준 Spotlight mdfind 대비 p95 6.00배 빠름, 50만 파일 8GB 등급 macOS 70.1 MiB (0.36 ms) / Windows 42.6 MiB (0.93 ms), 대기 CPU 0.0%">
</picture>
</div>

[docs/BENCHMARK.md](../BENCHMARK.md) 기준에 따라 **CLI 레이어와 상주 인메모리 엔진 수치를 엄격히 분리**해 공개합니다. 콜드 `lumen query`는 동일 레이어의 `mdfind` CLI와 비교하며(`p95` 기준 `6.00×` 빠름), 상주 `lumen serve` 및 `500k` / `1.67M` 엔진 지표는 별도 레이어로 보고합니다.

<details>
<summary>정확한 벤치마크 수치 &amp; 로컬 재현 명령 펼치기</summary>

### 1. 동일 레이어 CLI vs. macOS Spotlight ([`benchmarks/v0.5.1-spotlight.md`](../../benchmarks/v0.5.1-spotlight.md))
측정 환경: Apple M5 Max (`128 GiB` RAM, `macOS 27.0.1`, 공개 저장소의 검증된 `50`개 파일 대상 교차 순서 `150`회 쿼리):

| 엔진 &amp; 레이어 | p50 | p95 | p99 | Max | 비고 |
| :--- | ---: | ---: | ---: | ---: | :--- |
| **Spotlight (`mdfind` CLI)** | 42.782 ms | 46.508 ms | 50.077 ms | 60.000 ms | OS 메타데이터 CLI 기준선 |
| **Lumen (`lumen query` CLI)** | **6.431 ms** | **7.756 ms** | **9.902 ms** | **10.127 ms** | 동일 레이어 콜드 CLI (**p95 6.00× 빠름**) |
| **Lumen (`lumen serve` 데몬)** | **0.013 ms** | **0.031 ms** | **0.057 ms** | **0.078 ms** | 상주 JSONL 데몬 (`10.59 MiB` RSS, 별도 표기) |

### 2. 크로스 플랫폼 `8gb` 저메모리 매트릭스 ([`benchmarks/v0.9-matrix.md`](../../benchmarks/v0.9-matrix.md))
`500,000`개 파일, `LUMEN_RAM_TIER_GIB=8` (`NameSoA` 상한 `128 MiB`) 환경에서 동시 생성/이름변경/삭제 수행 (`100%` Top-20 재현율):

| 플랫폼 &amp; CPU | 상주 메모리 | `name` p50 | `name` p95 / p99 | `pinyin` p50 | Top-20 재현율 |
| :--- | ---: | ---: | ---: | ---: | ---: |
| **macOS `arm64`** (M5 Max `8gb` 등급) | **70.1 MiB** RSS | **0.360 ms** | 0.475 / 0.547 ms | **0.364 ms** | 2,000 / 2,000 (100%) |
| **Windows 11 `x64`** (Ryzen 7 5800X AVX2, `8gb` 등급) | **42.6 MiB** WS | **0.937 ms** | 1.125 / 1.200 ms | **0.933 ms** | 4,000 / 4,000 (100%) |

### 3. 추가 검증 서브시스템 지표
- **실제 디스크 `1,667,692` 항목**: 병음 이니셜 **0.79 ms**, 한자 2글자 **0.85–0.93 ms**, **144.7 MiB** RAM.
- **실시간 증분 델타 패치**: 생성/이름변경/삭제 시 **0.13–0.29 ms** 제자리 반영 (`disk_fallbacks == 0`).
- **재인덱싱 없는 2자 CJK Bigram &amp; SoA 필터**: 2자 CJK 본문 검색 **395×–3,399×** 가속; `s:`/`m:` 인메모리 필터 추가 `stat()` 없이 **0.282–0.423 ms** p50.
- **양자화 하이브리드 벡터 &amp; 대기 전력**: 768d 벡터를 **872 B/vector**(`f16` 대비 메모리 **43.2%** 절감, Top-10 재현율 `>= 98%`)로 압축; `lumen watch` 유휴 CPU **~265×** 절감(양 OS 정상 유휴 **`0.0%`**, `IDLEW` `491 → 14`).

```sh
cargo build --release --locked
python3 scripts/benchmark.py --entries 500000 --profile 8gb
```

</details>

---

<a id="architecture-privacy"></a>
## 아키텍처 &amp; 4가지 프라이버시 경계

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../assets/architecture-privacy-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="../assets/architecture-privacy-light.svg">
  <img src="../assets/architecture-privacy-light.svg" width="920" alt="Lumen 공통 Rust 아키텍처 및 4가지 프라이버시 경계">
</picture>
</div>

1. **텔레메트리 제로 &amp; 해시 빈도 저장**: 분석 추적, 계정 로그인, 백그라운드 업로드가 전혀 없습니다. 사용 빈도(Frecency)는 평문 경로가 아닌 비가역 `SHA-256` 해시로만 저장되며, 사용자가 직접 `tr` / `ai`를 지정된 원격 엔드포인트로 제출할 때만 외부 요청을 보냅니다.
2. **클라우드 파일 무단 다운로드 차단**: iCloud Drive(`SF_DATALESS` + `O_NOFOLLOW_ANY`)와 OneDrive(`FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`)의 온라인 전용 플레이스홀더는 메타데이터만 인덱싱하며, 백그라운드 검색·정렬 중 파일을 내려받지 않습니다.
3. **비밀번호 필드 즉시 중단 &amp; 클립보드 기록 기본 비활성화**: 비밀번호 입력란이나 5종 비밀번호 관리자 마커가 감지되면 선택·클립보드 폴백을 즉시 중단합니다. 클립보드 기록은 양 OS 모두 **기본 꺼짐**이며, `rdpclip.exe` 등 원격 데스크톱 브리지를 건너뛰고 60초 임시 빠른 가져오기를 디스크 저장과 분리합니다.
4. **최소 권한 &amp; 서명 검증 업데이트**: 기본 검색, 미리보기, 스니펫, 사전, 환율 계산은 손쉬운 사용 권한 없이 동작합니다. 자동 업데이트는 `ECDSA P-256 + SHA-256` 봉투 검증으로 롤백을 차단하며, `v0.12.1+`는 사용자명·토큰·검색어·경로를 자동 제거하는 **원클릭 비식별 진단 리포트 내보내기**를 제공합니다.

---

<a id="workflows"></a>
## 핵심 워크플로

- **01 · 전체 디스크 Rust 검색 &amp; 통합 미리보기**: 공유 `crates/lumen-domain`이 파일명, 병음, 카멜케이스 약어, 1글자 오타, `content_cjk_bigram`, 시맨틱 벡터를 RRF로 통합 순위화해 폴더 이름이 본문 정확 일치를 밀어내는 문제를 막습니다. `⌘Y` / `Ctrl+Y` 또는 `Space`로 Markdown, Word/RTF, 다중 시트 Excel, 코드, 매치 페이지가 강조된 PDF를 바로 확인합니다.
- **02 · 열기/저장 Quick Switch &amp; `Tab` 폴더 드릴다운**: 열기·저장 대화상자에서 현재 Finder/탐색기 폴더를 고정하거나 원하는 경로로 점프하면서도 저장 파일명을 지우지 않습니다. 폴더에서 `Tab`을 누르면 공백 포함 경로도 안전하게 탐색하며, `⌘K` / `Ctrl+K`로 AI 도구 열기, 터미널, 파일 복사, Windows 관리자 권한 실행(`Ctrl+Shift+Enter`)을 호출합니다.
- **03 · 더블탭 보조키 호출, 단독 `Win` 키 &amp; 커스텀 단축키 (`v0.13.0`)**: 공유 순수 Rust `DoubleTapState`로 macOS(`Ctrl`/`Option`/`Shift`/`Cmd`)·Windows(`Ctrl`/`Alt`/`Shift`/`Win`) 더블탭 및 단독 `Win`/`RWin` 호출을 지원하며 실시간 OS 충돌 감지 및 스왑·초기화를 제공합니다.
- **04 · 앱 간 선택 연동, 영구 스니펫 &amp; 강화 클립보드 (`v0.13.0`)**: 네이티브 앱·브라우저·Electron/VS Code에서 텍스트/파일(최대 32개)을 캡처해 `tr` + `⌘↵`/`Ctrl+↵`로 제자리 치환합니다. 클립보드 기록 강화(`#87` / PR `#98`)는 전용 단축키 무접두 직접 검색, 정확한 `image`/`图片` 필터, `Shift`/`⌘`/`Ctrl` 및 번호 다중 선택, 인라인 편집·병합, 이미지+텍스트 리치 붙여넣기(RTFD/`CF_HTML`), `⌘/Ctrl+↵` 연속 붙여넣기 복귀, 삭제 확인, 기간×유형 정리를 지원합니다.
- **05 · Personal Agent 2.0, 병렬 세션 &amp; 옵트인 LAN HTTP (`v0.13.0`)**: `ai`/`qa` 응답의 `[1] file.pdf · P.12` 클릭 점프와 Diff 승인 카드(자동 백업·원클릭 복원)를 제공하며, Windows도 macOS와 동등한 **병렬 멀티세션 Agent**를 지원합니다. **Gemma 2**, 로컬 **oMLX/Ollama**, **옵트인 LAN/사설 HTTP**(기본 루프백, `#93`), `MEMORY.md`, `SKILL.md`, 순수 Rust MCP 지원.
- **06 · 배터리 우선 Schema v6, 마이그레이션 &amp; 8개 언어 (`v0.13.0`)**: `PowerPolicy` + E-core/EcoQoS가 배터리 시 무거운 벡터/이미지 인덱싱을 연기하고 Schema v6 외부 콘텐츠 `content_fts`와 `scope_policy_v7`으로 중복 저장 제거 및 O(1) 커버리지를 제공합니다. Alfred/Raycast 무비밀 가져오기, `win 21` 타일링, 오프라인 환율, 8개 언어 UI 포함.

---

<a id="comparison"></a>
## 솔직한 비교

| 기능 | **Lumen** | Spotlight | Raycast | Alfred | Everything (Win) |
| :--- | :---: | :---: | :---: | :---: | :---: |
| **지원 플랫폼** | **macOS 14+ &amp; Win 10/11** | macOS 전용 | macOS + Win (베타/유료) | macOS 전용 | Windows 전용 |
| **라이선스 &amp; 가격** | **MIT · 평생 $0** | OS 기본 내장 | 기본 무료 / Pro·AI 유료 | Powerpack 유료 | 프리웨어 (비공개 소스) |
| **전체 디스크 속도 &amp; RAM** | **0.36–0.93 ms** (50만 개 `42.6–70.1 MiB`) | 새 파일/CJK에서 느릴 수 있음 | Spotlight/기본 인덱스 의존 | Spotlight 기반 | **서브밀리초 NTFS MFT** |
| **열기/저장 Quick Switch** | **기본 내장** | 없음 | 없음 | 없음 | Listary 등 별도 앱 필요 |
| **오프라인 로컬 / LAN AI &amp; PDF RAG** | **내장 (Gemma 2 / Ollama / LAN)** | OS/클라우드 연동 | 유료 구독 또는 BYOK | 워크플로만 지원 | 없음 |
| **리치 다중 선택 클립보드** | **내장 (기본 꺼짐 · RTFD/`CF_HTML`)** | 없음 | 기본 / Pro 기록 | Powerpack 유료 | 없음 |
| **탐색기 `Space` QuickLook** | **기본 내장 (Windows)** | macOS Finder만 | 없음 | 없음 | 외부 QuickLook 필요 |
| **500+ SaaS 확장 스토어** | **없음** (MCP &amp; Quicklinks) | 없음 | **최고 수준 생태계** | **방대한 워크플로** | 없음 |

**단점 및 다른 도구를 선택해야 할 때:**
- **수백 개의 SaaS 확장(Linear, Jira, Figma, Notion)에 업무가 묶여 있다면**: Raycast 또는 Alfred를 `⌘Space`에 그대로 유지하고 Lumen을 `⌥Space`에 두어 공존시키세요.
- **macOS 코드 서명**: 커뮤니티 빌드는 Apple 공증 대신 ad-hoc 서명이 적용되므로 `--no-quarantine` 또는 1회성 `xattr` 실행이 필요합니다.
- **Linux 호스트**: 아직 지원하지 않습니다 (`macOS 14+` 및 `Windows 10/11 x64` 전용).

---

<a id="also-from-surfire"></a>
## Surfire의 다른 오픈소스 프로젝트

- **[Surfire/Vela](https://github.com/Surfire/Vela)** — 오픈소스(AGPL-3.0 + MIT Protocol) 무블랙아웃 120Hz 네이티브 가상 보조 디스플레이 &amp; 제로 VPN 원격 데스크톱. **macOS, Windows 및 Android**(네이티브 Desktop Viewer 포함)를 지원하며 적응형 HiDPI 가상 디스플레이, 중국어 IME Unicode 브리지, 생체 잠금 해제, QUIC/`iroh` P2P 및 USB-C 전송을 제공합니다.

---

## 소스에서 빌드 &amp; 문서

<details>
<summary>빌드 명령, 검증 게이트 및 전체 문서 색인 펼치기</summary>

```sh
# macOS (Rust + Swift 5.10+ / Xcode Command Line Tools)
scripts/build-app.sh
open target/Lumen.app

# Windows (PowerShell + Rust + WebView2)
cargo test --manifest-path windows/Cargo.toml --locked
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-win-installer.ps1
```

- **문서**: [아키텍처](../ARCHITECTURE.md) · [벤치마크 규약](../BENCHMARK.md) · [호환성](../COMPATIBILITY.md) · [오프라인 Gemma 2](../offline-gemma.md) · [멀티모달 이미지 검색](../offline-image-search.md) · [업그레이드 &amp; 롤백](../UPGRADING.md) · [변경 이력](../../CHANGELOG.md) · [Wiki](https://github.com/Surfire/Lumen/wiki)

</details>

## Star History

<a href="https://www.star-history.com/#Surfire/Lumen&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=Surfire/Lumen&type=Date" />
 </picture>
</a>

## 라이선스 및 상표 안내

- **소스 코드**: [MIT License](../../LICENSE)로 배포됩니다. Tinycast, Oil Find, DigUp, Luminator Index에서 영감을 받아 독자적으로 개발되었습니다.
- **명칭 및 공식 아이콘**: Lumen 명칭과 공식 종이접기 사슴 로고는 Surfire의 유보 상표입니다. MIT 라이선스는 상표권을 부여하지 않습니다. 포크는 공식 출처나 보증을 암시해서는 안 됩니다. (공식 자산에는 `app/Assets/`, `windows/assets/`, `assets/readme/lumen-logo.png` 포함.)
