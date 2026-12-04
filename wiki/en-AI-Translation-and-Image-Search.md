> [← Back to Home](Home) · [简体中文](zh-AI-Translation-and-Image-Search)

# Translation (`tr`), Q&A (`qa`), Local AI & Offline Image Search (`img`)

Lumen requires **zero subscriptions and zero cloud accounts**. Configure local models (`oMLX` / `Ollama`), any OpenAI-compatible HTTPS endpoint, and completely offline **EmbeddingGemma 2** semantic document & image search inside **Settings → AI & Models**.

> **Privacy Boundary**: `tr` and `qa` requests are sent **only** when you explicitly press Enter, strictly to the endpoint you configured. Pure filename search and previews load zero AI models.

---

## 1. Streaming Translation: `tr`

### Supported Prefixes
| Style | Examples | Behavior |
| :--- | :--- | :--- |
| Auto-direction (`zh` ↔ `en`) | `tr Hello world` / `translate ...` / `译 你好` / `翻译 ...` | Automatically detects Chinese ↔ English |
| With selected/fresh text | Select text and type `tr` or `tr:ja` | Translates attached selection or 60s-fresh clipboard text |
| Explicit target language | `tr:zh Launch notes`, `tr:ja Good morning`, `tr French Hello`, `译日 早上好` | Supports `:`, `：`, space, or compact Chinese prefix |

### 12 Supported Target Languages
Simplified Chinese (`zh`), Traditional Chinese (`zh-tw`), English (`en`), French (`fr`), German (`de`), Japanese (`ja`), Russian (`ru`), Korean (`ko`), Spanish (`es`), Portuguese (`pt`), Italian (`it`), and Arabic (`ar`).

> **Tip for Italian**: Use `tr:it <text>` or `tr Italian <text>` (bare `tr it ...` avoids misreading the English pronoun `"it"` as a language code).

### Actions
- **`↩` (`Enter`)**: Start streaming translation; press **`↩`** again when finished to copy the translated text.
- **`⌘↩` (macOS) / `Ctrl+↩` (Windows)**: **Replace the original text in place** when captured from an editable field.
- **`Esc`**: Cancel an in-flight stream immediately.
- You can also open the dedicated side-by-side **Translation Panel** from the menu bar / system tray for longer passages.

---

## 2. Instant Q&A: `qa`

- **Usage**: Type `qa <question>` (e.g., `qa How does Rust atomic file replacement work?`), or summon with selected text and type `qa` / `qa summarize key risks`.
- **Controls**:
  - `↩` submits and streams via SSE; press `↩` again to copy the answer.
  - Use **`PgUp` / `PgDn`** to scroll longer answers.
  - Press **`Esc`** at any time to abort.
- **Clean boundary**: `qa` is prompt-only—it never silently browses the web or attaches local files behind your back.

### Configuring Providers for `tr` and `qa`
Open **Settings → AI & Models → Translation & Q&A Providers**:
1. **Free Local Providers (Recommended)**:
   - **oMLX**: preset `http://127.0.0.1:8000/v1`
   - **Ollama**: preset `http://127.0.0.1:11434/v1`
   - Plain HTTP is permitted strictly for loopback addresses (`127.0.0.1`, `[::1]`, `localhost`).
2. **Custom OpenAI-Compatible HTTPS API**: Click **New Provider**, enter your `https://.../v1` base URL and API key, click **Test Connection** or **List Models** to pick a chat model, and save.
3. **Key Isolation**: Saved API keys are strictly bound to both the provider and its endpoint URL (changing an endpoint never leaks the old key to the new host). Keys live in user-only `0600` / Keychain storage on macOS and current-user DACL storage on Windows.

---

## 3. Offline Semantic Document Search

Enable semantic search to find indexed document passages by meaning—even when you don't remember the filename or exact keywords.

### Option A: Built-In EmbeddingGemma 2 (100% Offline)
1. Under **Settings → Index**, add the document folders you want indexed for content and semantics.
2. Under **Settings → AI & Models**, select **Built-in Gemma 2** as your text embedding engine.
3. Pick a download source: **HuggingFace** or **HF-Mirror** (auto-selected in Mainland China timezones).
   - **Windows Offline Import**: Air-gapped or slow-network Windows hosts can import pre-downloaded `embeddinggemma-2-Q8_0.gguf` and `mmproj-embeddinggemma-2-Q8_0.gguf` directly inside Settings (verified by exact byte size + SHA-256).
4. Once downloaded and verified, Lumen backfills text embeddings automatically in the background with a live `embedded / limit` progress bar.

### Option B: Local Loopback `oMLX` / `Ollama` Embedding Server
1. Switch the text embedding engine to **Local Server (oMLX / Ollama)**.
2. Enter your loopback endpoint (`http://127.0.0.1:8000/v1`, `http://127.0.0.1:11434/v1`, or `unix:///...` on macOS) and pick an embedding model.
3. Vectors are partitioned by `model_name + dimension`, so switching models or ports stays clean—and stopping the local server never breaks filename search, FTS5 content search, or built-in image search.

---

## 4. 100% Offline Image Search (`img`) & Local OCR

Find screenshots and photos by describing what's inside them—completely offline.

### Using `img`
1. Download/enable the **Gemma 2 Vision Projector** (`mmproj-embeddinggemma-2-Q8_0.gguf`) in **Settings → AI & Models**.
2. Choose local photo/screenshot folders under **Settings → Index**.
3. Supported formats: `PNG`, `JPEG/JPG`, `HEIC/HEIF`, `WebP` (up to 12 MiB / 32 MP per image; cloud-only placeholders are never downloaded).
4. Newest images are indexed first (`mtime DESC`) automatically in the background.
5. **Search**:
   - Explicit image mode: **`img red sailboat`**, **`img whiteboard architecture`**, **`img receipt screenshot`**
   - Main bar auto-recall: natural keywords typed in the main bar also surface high-confidence visual matches below exact filename hits.

### Offline Image OCR
Toggle **Image OCR** under **Settings → Index** to extract text from local screenshots and scanned images into full-text search:
- **macOS**: Native **Apple Vision OCR**.
- **Windows**: Native WinRT **`Windows.Media.Ocr`** using your installed Windows OCR language packs (e.g., `en-US`, `zh-Hans-CN`).

---

## 5. Memory Budgets & Quiet Thermal Pacing

- **Zero AI RAM when unused**: Pure filename search, previews, Quick Switch, and Snippets load no AI models—holding 1.67M real files in **~144.7 MiB** RAM (hard-capped at `256 MiB` on `< 64 GiB` machines).
- **Automatic RAM-scaled vector budgets**: Vectors use compact `f16` storage (half the RAM of `f32`) with automatic ceilings scaled to physical RAM: **2.5%** for text vectors (~`410 MiB` on 16GB / ~`614 MiB` on 24GB, max `1,024 MiB`) and **1%** for image vectors (~`164 MiB` on 16GB / ~`246 MiB` on 24GB, max `512 MiB`).
- **Thermal & lifecycle discipline**: macOS monitors Darwin thermal pressure and battery state to throttle background embedding quietly; Windows auto-selects **Vulkan GPU** or **CPU AVX2** inside a Job Object so the runtime exits cleanly with the app.

---

**Next Guide**: [Permanent Snippets, Clipboard History & Daily Utilities →](en-Snippets-Clipboard-and-Utilities)
