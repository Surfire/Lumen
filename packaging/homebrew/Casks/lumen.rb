cask "lumen" do
  # Synced with Surfire/homebrew-tap Casks/lumen.rb on release.
  version "0.10.0"
  sha256 "b82bec9804a7e8768a110aa9f96cbe51b80ef34411657f28ee16a5e9de5622f0"

  url "https://github.com/Surfire/Lumen/releases/download/v#{version}/Lumen-macos-arm64.zip"
  name "Lumen"
  desc "Millisecond macOS whole-disk search, Open/Save Quick Switch, and offline AI launcher"
  homepage "https://github.com/Surfire/Lumen"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Lumen.app"

  caveats <<~EOS
    Community ad-hoc builds (without Apple Developer ID notarization) may trigger
    macOS Gatekeeper on first launch. Install with:
      brew install --cask --no-quarantine surfire/tap/lumen
    Or remove quarantine once after install:
      xattr -dr com.apple.quarantine "/Applications/Lumen.app"
  EOS

  uninstall quit: "io.github.surfire.lumen"

  zap trash: [
    "~/Library/Application Support/Lumen",
    "~/Library/Preferences/io.github.surfire.lumen.plist",
  ]
end
