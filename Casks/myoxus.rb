cask "myoxus" do
  arch arm: "arm64", intel: "x64"

  version "0.42.4"
  sha256 arm: "b28bfb6b842dfc9cee2da3069a2635a7ba467b9ec38b7b56d835f0366cfa7c80",
         intel: "c4b45b8a0dc06d1a6f5c36558ddd38b882f65bbdd141b4e910f97c8cef50739c"

  url "https://github.com/superions/myoxus/releases/download/macos-client-v0.42.4/myoxus-0.42.4-stable-macos-#{arch}.dmg"
  name "Myoxus"
  desc "Collaborative workspace"
  homepage "https://github.com/superions/myoxus"

  depends_on :macos

  app "Myoxus.app"
end
