cask "myoxus" do
  arch arm: "arm64", intel: "x64"

  version "0.42.6"
  sha256 arm: "c8d0aff6aaf5201be846e3258a4c5ea97fd8c0f4c604ec7b779282c3b5a8e654",
         intel: "106ec79bb50389813edadd68ad705433ac4d356bc253e41e827866fb520199bc"

  url "https://github.com/superions/myoxus/releases/download/macos-client-v0.42.6/myoxus-0.42.6-stable-macos-#{arch}.dmg"
  name "Myoxus"
  desc "Collaborative workspace"
  homepage "https://github.com/superions/myoxus"

  depends_on :macos

  app "Myoxus.app"
end
