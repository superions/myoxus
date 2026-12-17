cask "myoxus" do
  arch arm: "arm64", intel: "x64"

  version "0.42.5"
  sha256 arm: "7b0e9b820e58e5ca7df607e5625b45f3127e5e99c9a713ed17c105847218eb59",
         intel: "a00f8d7caba3c5af84a55ed7d2c8c57f98ca314545b62099769923405875c3dc"

  url "https://github.com/superions/myoxus/releases/download/macos-client-v0.42.5/myoxus-0.42.5-stable-macos-#{arch}.dmg"
  name "Myoxus"
  desc "Collaborative workspace"
  homepage "https://github.com/superions/myoxus"

  depends_on :macos

  app "Myoxus.app"
end
