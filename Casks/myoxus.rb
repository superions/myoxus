cask "myoxus" do
  arch arm: "arm64", intel: "x64"

  version "0.42.8"
  sha256 arm: "64a4ed8e4c281996cf670c492f329ea0dc73f130267c6603a2ef226a95afe118",
         intel: "b436b53120357046cbc1a8acd174e65f98822102a13114dbcedb742f1bc3d6a6"

  url "https://github.com/superions/myoxus/releases/download/macos-client-v0.42.8/myoxus-0.42.8-stable-macos-#{arch}.dmg"
  name "Myoxus"
  desc "Collaborative workspace"
  homepage "https://github.com/superions/myoxus"

  depends_on :macos

  app "Myoxus.app"
end
