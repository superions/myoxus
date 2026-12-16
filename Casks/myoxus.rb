cask "myoxus" do
  arch arm: "arm64", intel: "x64"

  version "0.42.2"
  sha256 arm: "890ae3960d84eee83d4824174f881090f91cc958ad98ea36900ce569be2901c2",
         intel: "a7612a2d41903220124b7eab746603163b5082260baa37c4c46757dce27f005b"

  url "https://github.com/superions/myoxus/releases/download/macos-client-v0.42.2/myoxus-0.42.2-stable-macos-#{arch}.dmg"
  name "Myoxus"
  desc "Collaborative workspace"
  homepage "https://github.com/superions/myoxus"

  depends_on :macos

  app "Myoxus.app"
end
