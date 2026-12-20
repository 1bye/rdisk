class Rdisk < Formula
  desc "Disk-cleaning CLI and agent for macOS and SSH hosts"
  homepage "https://github.com/1bye/rdisk"
  version "0.1.0"
  license "MIT OR Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/1bye/rdisk/releases/download/v#{version}/rdisk-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_AARCH64_APPLE_DARWIN_SHA256"
    else
      url "https://github.com/1bye/rdisk/releases/download/v#{version}/rdisk-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_X86_64_APPLE_DARWIN_SHA256"
    end
  end

  def install
    bin.install "rdisk/rdisk" => "rdisk"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/rdisk --version")
  end
end
