import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_DIR = path.resolve(__dirname, "..");

function readUiFile(name) {
  return fs.readFileSync(path.join(UI_DIR, name), "utf8");
}

function stripCssComments(css) {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

/**
 * Parses top-level CSS blocks into `{ prelude, body }` entries using balanced braces.
 */
function parseTopLevelBlocks(css) {
  const src = stripCssComments(css);
  const blocks = [];
  let i = 0;
  const len = src.length;

  while (i < len) {
    while (i < len && /\s/.test(src[i])) i++;
    if (i >= len) break;

    const braceStart = src.indexOf("{", i);
    if (braceStart === -1) break;

    const prelude = src.slice(i, braceStart).trim().replace(/\s+/g, " ");
    let depth = 1;
    let j = braceStart + 1;
    while (j < len && depth > 0) {
      if (src[j] === "{") depth++;
      else if (src[j] === "}") depth--;
      j++;
    }
    const body = src.slice(braceStart + 1, j - 1);
    blocks.push({ prelude, body });
    i = j;
  }

  return blocks;
}

function parseCustomProperties(body) {
  const props = new Map();
  const re = /(--[a-zA-Z0-9_-]+)\s*:\s*([^;]+);/g;
  let match;
  while ((match = re.exec(body)) !== null) {
    props.set(match[1], match[2].trim());
  }
  return props;
}

function hexToRelativeLuminance(hex) {
  const m = /^#([0-9a-f]{6})$/i.exec(hex.trim());
  assert.ok(m, `Expected 6-digit hex color, got: ${hex}`);
  const rgb = [0, 2, 4].map((offset) => {
    const channel = parseInt(m[1].slice(offset, offset + 2), 16) / 255;
    return channel <= 0.03928
      ? channel / 12.92
      : Math.pow((channel + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
}

function parseRgbaAlpha(value) {
  const m = /rgba\(\s*\d+\s*,\s*\d+\s*,\s*\d+\s*,\s*([0-9.]+)\s*\)/i.exec(value);
  assert.ok(m, `Expected rgba() value, got: ${value}`);
  return parseFloat(m[1]);
}

function extractLumenTokenRef(value) {
  const m = /^var\(\s*(--lumen-[a-zA-Z0-9_-]+)(?:\s*,[\s\S]*)?\)$/.exec(value.trim());
  return m ? m[1] : null;
}

function isBareRootSelector(selectorList) {
  return selectorList.split(",").some((sel) => {
    const s = sel.trim();
    return /^:root(?::not\([^)]*\)|\.dark|\[data-theme=["']dark["']\])*$/.test(s);
  });
}

test("all four Windows HTML surfaces load tokens.css before their surface stylesheet", () => {
  const surfaces = [
    ["index.html", "styles.css"],
    ["settings.html", "settings.css"],
    ["preview.html", "preview.css"],
    ["agent.html", "agent.css"],
  ];

  for (const [htmlFile, cssFile] of surfaces) {
    const html = readUiFile(htmlFile);
    const tokensIdx = html.indexOf('href="tokens.css"');
    const surfaceIdx = html.indexOf(`href="${cssFile}"`);
    assert.ok(tokensIdx !== -1, `${htmlFile} must load tokens.css`);
    assert.ok(surfaceIdx !== -1, `${htmlFile} must load ${cssFile}`);
    assert.ok(
      tokensIdx < surfaceIdx,
      `${htmlFile} must load tokens.css before ${cssFile}`
    );
  }
});

test("tokens.css defines matching dark palettes for system preference and explicit dark theme", () => {
  const blocks = parseTopLevelBlocks(readUiFile("tokens.css"));

  const lightRoot = blocks.find((b) => b.prelude === ":root");
  assert.ok(lightRoot, "tokens.css must define :root");
  const lightTokens = parseCustomProperties(lightRoot.body);

  const systemDarkMedia = blocks.find(
    (b) => b.prelude === "@media (prefers-color-scheme: dark)"
  );
  assert.ok(systemDarkMedia, "tokens.css must define @media (prefers-color-scheme: dark)");
  const systemDarkInner = parseTopLevelBlocks(systemDarkMedia.body).find(
    (b) => b.prelude === ':root:not(.theme-light):not([data-theme="light"])'
  );
  assert.ok(
    systemDarkInner,
    'tokens.css @media (prefers-color-scheme: dark) must target :root:not(.theme-light):not([data-theme="light"])'
  );

  const explicitDark = blocks.find(
    (b) =>
      b.prelude.includes(":root.dark") &&
      b.prelude.includes(':root[data-theme="dark"]')
  );
  assert.ok(
    explicitDark,
    'tokens.css must define :root.dark, :root[data-theme="dark"]'
  );

  const systemDarkTokens = parseCustomProperties(systemDarkInner.body);
  const explicitDarkTokens = parseCustomProperties(explicitDark.body);

  assert.deepEqual(
    Object.fromEntries(systemDarkTokens),
    Object.fromEntries(explicitDarkTokens),
    "System dark and explicit dark token maps in tokens.css must match identically"
  );

  const requiredSharedTokens = [
    "--lumen-sidebar",
    "--lumen-canvas",
    "--lumen-well",
    "--lumen-card",
    "--lumen-input",
    "--lumen-nav-active",
    "--lumen-nav-indicator",
    "--lumen-nav-active-title",
    "--lumen-nav-active-sub",
    "--lumen-row-hover",
    "--lumen-row-active",
    "--lumen-row-active-border",
    "--lumen-banner-bg",
    "--lumen-footer-bg",
    "--lumen-badge-bg",
    "--lumen-kbd-bg",
    "--lumen-scrollbar-thumb",
    "--lumen-border-card",
    "--lumen-border-well",
    "--lumen-border-input",
    "--lumen-hairline",
    "--lumen-amber",
    "--lumen-amber-soft",
    "--lumen-amber-border",
    "--lumen-warning",
    "--lumen-warning-bg",
    "--lumen-red",
    "--lumen-red-bg",
    "--lumen-green",
    "--lumen-green-bg",
    "--lumen-cloud",
    "--lumen-cloud-bg",
    "--lumen-text-primary",
    "--lumen-text-secondary",
    "--lumen-text-tertiary",
    "--lumen-focus-ring",
  ];

  for (const token of requiredSharedTokens) {
    assert.ok(lightTokens.has(token), `tokens.css light :root missing ${token}`);
    assert.ok(systemDarkTokens.has(token), `tokens.css dark mode missing ${token}`);
  }
});

test("tokens.css dark elevation ladder increases strictly monotonically in luminance", () => {
  const blocks = parseTopLevelBlocks(readUiFile("tokens.css"));
  const explicitDark = blocks.find(
    (b) =>
      b.prelude.includes(":root.dark") &&
      b.prelude.includes(':root[data-theme="dark"]')
  );
  assert.ok(explicitDark);
  const darkTokens = parseCustomProperties(explicitDark.body);

  const ladder = [
    ["--lumen-sidebar", "#141416"],
    ["--lumen-canvas", "#18181b"],
    ["--lumen-well", "#1d1d21"],
    ["--lumen-card", "#242429"],
    ["--lumen-input", "#2c2c32"],
  ];

  let prevLum = -1;
  let prevName = "";
  for (const [token, expectedHex] of ladder) {
    const actual = darkTokens.get(token);
    assert.equal(
      actual?.toLowerCase(),
      expectedHex,
      `Expected ${token} to be ${expectedHex}, got ${actual}`
    );
    const lum = hexToRelativeLuminance(actual);
    if (prevLum >= 0) {
      assert.ok(
        lum > prevLum,
        `Dark elevation luminance must increase: ${token} (${actual}, L=${lum.toFixed(5)}) must be brighter than ${prevName} (L=${prevLum.toFixed(5)})`
      );
    }
    prevLum = lum;
    prevName = token;
  }
});

test("tokens.css prefers-contrast: more strengthens borders for light, explicit dark, and system dark", () => {
  const blocks = parseTopLevelBlocks(readUiFile("tokens.css"));
  const lightTokens = parseCustomProperties(
    blocks.find((b) => b.prelude === ":root").body
  );
  const darkTokens = parseCustomProperties(
    blocks.find((b) => b.prelude.includes(":root.dark")).body
  );

  const contrastBlock = blocks.find(
    (b) => b.prelude === "@media (prefers-contrast: more)"
  );
  assert.ok(contrastBlock, "tokens.css must define @media (prefers-contrast: more)");
  const contrastInner = parseTopLevelBlocks(contrastBlock.body);

  const contrastLight = contrastInner.find((b) => b.prelude === ":root");
  assert.ok(contrastLight, "prefers-contrast: more must define light :root overrides");
  const contrastLightTokens = parseCustomProperties(contrastLight.body);

  const contrastExplicitDark = contrastInner.find(
    (b) =>
      b.prelude.includes(":root.dark") &&
      b.prelude.includes(':root[data-theme="dark"]')
  );
  assert.ok(
    contrastExplicitDark,
    'prefers-contrast: more must define :root.dark, :root[data-theme="dark"] overrides'
  );
  const contrastExplicitDarkTokens = parseCustomProperties(contrastExplicitDark.body);

  const contrastSystemDarkMedia = blocks.find(
    (b) =>
      b.prelude === "@media (prefers-contrast: more) and (prefers-color-scheme: dark)" ||
      b.prelude === "@media (prefers-color-scheme: dark) and (prefers-contrast: more)"
  );
  assert.ok(
    contrastSystemDarkMedia,
    "tokens.css must define dark high-contrast overrides for system dark mode (prefers-contrast: more and prefers-color-scheme: dark)"
  );
  const contrastSystemDarkInner = parseTopLevelBlocks(
    contrastSystemDarkMedia.body
  ).find((b) => b.prelude === ':root:not(.theme-light):not([data-theme="light"])');
  assert.ok(
    contrastSystemDarkInner,
    'System dark prefers-contrast block must target :root:not(.theme-light):not([data-theme="light"])'
  );
  const contrastSystemDarkTokens = parseCustomProperties(
    contrastSystemDarkInner.body
  );

  assert.deepEqual(
    Object.fromEntries(contrastSystemDarkTokens),
    Object.fromEntries(contrastExplicitDarkTokens),
    "System dark and explicit dark high-contrast border tokens must match"
  );

  const borderTokens = [
    "--lumen-border-card",
    "--lumen-border-well",
    "--lumen-border-input",
    "--lumen-hairline",
    "--lumen-focus-ring",
  ];

  for (const token of borderTokens) {
    assert.ok(
      parseRgbaAlpha(contrastLightTokens.get(token)) >
        parseRgbaAlpha(lightTokens.get(token)),
      `Light high-contrast ${token} must have higher alpha than default light`
    );
    assert.ok(
      parseRgbaAlpha(contrastExplicitDarkTokens.get(token)) >
        parseRgbaAlpha(darkTokens.get(token)),
      `Dark high-contrast ${token} must have higher alpha than default dark`
    );
  }
});

test("surface stylesheets bind all :root aliases to --lumen-* tokens and contain no :root dark override blocks", () => {
  const tokenBlocks = parseTopLevelBlocks(readUiFile("tokens.css"));
  const canonicalTokens = parseCustomProperties(
    tokenBlocks.find((b) => b.prelude === ":root").body
  );

  const surfaceFiles = ["styles.css", "preview.css", "settings.css"];

  for (const file of surfaceFiles) {
    const blocks = parseTopLevelBlocks(readUiFile(file));

    const rootBlock = blocks.find((b) => b.prelude === ":root");
    assert.ok(rootBlock, `${file} must define a :root alias block`);
    const rootProps = parseCustomProperties(rootBlock.body);
    assert.ok(rootProps.size > 0, `${file} :root must define custom properties`);

    for (const [prop, value] of rootProps.entries()) {
      const ref = extractLumenTokenRef(value);
      assert.ok(
        ref,
        `${file} :root property ${prop} must bind to var(--lumen-*), got: ${value}`
      );
      assert.ok(
        canonicalTokens.has(ref),
        `${file} :root property ${prop} references unknown token ${ref} not defined in tokens.css`
      );
    }

    for (const block of blocks) {
      if (
        block.prelude.includes(":root.dark") ||
        block.prelude.includes(':root[data-theme="dark"]')
      ) {
        assert.ok(
          !isBareRootSelector(block.prelude),
          `${file} must not contain a hardcoded dark :root override block (${block.prelude})`
        );
      }

      if (block.prelude.startsWith("@media") && block.prelude.includes("prefers-color-scheme: dark")) {
        const inner = parseTopLevelBlocks(block.body);
        for (const innerBlock of inner) {
          assert.ok(
            !isBareRootSelector(innerBlock.prelude),
            `${file} must not contain a hardcoded @media (prefers-color-scheme: dark) :root block (${innerBlock.prelude})`
          );
        }
      }
    }
  }
});

test("settings.css maps elevation aliases to canonical --lumen-* tokens with well darker than card", () => {
  const tokenBlocks = parseTopLevelBlocks(readUiFile("tokens.css"));
  const darkTokens = parseCustomProperties(
    tokenBlocks.find((b) => b.prelude.includes(":root.dark")).body
  );

  const settingsCss = readUiFile("settings.css");
  const settingsBlocks = parseTopLevelBlocks(settingsCss);
  const settingsRoot = parseCustomProperties(
    settingsBlocks.find((b) => b.prelude === ":root").body
  );

  const expectedBindings = [
    ["--sidebar-bg", "--lumen-sidebar"],
    ["--canvas-bg", "--lumen-canvas"],
    ["--well-bg", "--lumen-well"],
    ["--card-bg", "--lumen-card"],
    ["--input-bg", "--lumen-input"],
  ];

  const resolvedDarkHexes = [];
  for (const [alias, expectedToken] of expectedBindings) {
    const val = settingsRoot.get(alias);
    assert.ok(val, `settings.css :root must define ${alias}`);
    const ref = extractLumenTokenRef(val);
    assert.equal(
      ref,
      expectedToken,
      `settings.css ${alias} must bind to ${expectedToken}, got ${val}`
    );
    resolvedDarkHexes.push([alias, darkTokens.get(ref)]);
  }

  for (let i = 1; i < resolvedDarkHexes.length; i++) {
    const [prevAlias, prevHex] = resolvedDarkHexes[i - 1];
    const [currAlias, currHex] = resolvedDarkHexes[i];
    const prevLum = hexToRelativeLuminance(prevHex);
    const currLum = hexToRelativeLuminance(currHex);
    assert.ok(
      currLum > prevLum,
      `Settings dark elevation must increase monotonically: ${currAlias} (${currHex}) must be brighter than ${prevAlias} (${prevHex})`
    );
  }

  // Verify form inputs use --input-bg and --input-border (sitting at top of elevation ladder)
  const fieldRule = settingsBlocks.find(
    (b) => b.prelude.includes(".field-input") && b.prelude.includes(".field-select")
  );
  assert.ok(fieldRule, "settings.css must define .field-input, .field-select rule");
  assert.match(fieldRule.body, /background:\s*var\(--input-bg\)/);
  assert.match(fieldRule.body, /border:\s*1px solid var\(--input-border\)/);
});

test("Windows stylesheets omit macOS-only -webkit-font-smoothing: antialiased", () => {
  const cssFiles = [
    "tokens.css",
    "styles.css",
    "settings.css",
    "agent.css",
    "preview.css",
  ];
  for (const file of cssFiles) {
    const css = stripCssComments(readUiFile(file));
    assert.ok(
      !/font-smoothing\s*:\s*antialiased/i.test(css),
      `${file} must not disable Windows ClearType via font-smoothing: antialiased`
    );
  }
});

test("tokens.css declares explicit color-scheme for forced light and dark themes", () => {
  const blocks = parseTopLevelBlocks(readUiFile("tokens.css"));
  const explicitLight = blocks.find(
    (b) =>
      b.prelude.includes(":root.theme-light") &&
      b.prelude.includes(':root[data-theme="light"]')
  );
  assert.ok(explicitLight, "tokens.css must target forced light theme for native scrollbars");
  assert.match(explicitLight.body, /color-scheme\s*:\s*light\s*;/);

  const explicitDark = blocks.find(
    (b) =>
      b.prelude.includes(":root.dark") &&
      b.prelude.includes(':root[data-theme="dark"]')
  );
  assert.ok(explicitDark);
  assert.match(explicitDark.body, /color-scheme\s*:\s*dark\s*;/);

  const systemDarkMedia = blocks.find(
    (b) => b.prelude === "@media (prefers-color-scheme: dark)"
  );
  const systemDarkInner = parseTopLevelBlocks(systemDarkMedia.body).find(
    (b) => b.prelude === ':root:not(.theme-light):not([data-theme="light"])'
  );
  assert.match(systemDarkInner.body, /color-scheme\s*:\s*dark\s*;/);
});

test("opaque reading scrollers keep explicit surface backgrounds for Windows ClearType and segmented pills never overflow", () => {
  const settingsBlocks = parseTopLevelBlocks(readUiFile("settings.css"));
  for (const [selector, expectedBg] of [
    [".settings-scroll", /background:\s*var\(--canvas-bg\)/],
    [".sidebar-nav", /background:\s*var\(--sidebar-bg\)/],
    [".sidebar-search-results", /background:\s*var\(--sidebar-bg\)/],
  ]) {
    const rule = settingsBlocks.find((b) => b.prelude === selector);
    assert.ok(rule, `settings.css must define ${selector}`);
    assert.match(
      rule.body,
      expectedBg,
      `${selector} must declare an opaque surface background so Chromium compositor preserves DirectWrite ClearType`
    );
  }

  const segmented = settingsBlocks.find((b) => b.prelude === ".segmented");
  assert.ok(segmented, "settings.css must define .segmented");
  assert.match(segmented.body, /flex-shrink\s*:\s*0/);
  assert.match(segmented.body, /flex-wrap\s*:\s*wrap/);
  assert.match(segmented.body, /max-width\s*:\s*100%/);

  const agentBlocks = parseTopLevelBlocks(readUiFile("agent.css"));
  for (const [selector, expectedBg] of [
    [".session-list, .skills-list", /background:\s*var\(--surface\)/],
    [".timeline", /background:\s*var\(--bg\)/],
  ]) {
    const rule = agentBlocks.find((b) => b.prelude === selector);
    assert.ok(rule, `agent.css must define ${selector}`);
    assert.match(
      rule.body,
      expectedBg,
      `${selector} must declare an opaque surface background for ClearType`
    );
  }
});
