# Signs a draft release's Windows ARM64, Linux and macOS downloads for the auto-updater.
#
#   powershell -ExecutionPolicy Bypass -File sign-release-downloads.ps1 <version>
#
# An installed RustCord only installs a download that carries a signature made
# with RustCord's update key (apps/rustcord/src/updater.rs). build-installer.cmd
# signs the Windows x64 installer where it's built. The other downloads
# are built by GitHub Actions when the version's tag is pushed and attached
# to the draft release, so they're signed afterwards, here, where the key is:
# this downloads them from the draft, checks them against the checksums the
# build published, has GitHub confirm that it built them from this version's
# commit, signs them with rustcord-sign and attaches the .sig files.
# Run it before publishing the release: a published release can't take files.

param([Parameter(Mandatory = $true)][string]$Version)
$ErrorActionPreference = 'Stop'
$repo = 'VRonGitHub/RustCord'
$tag = "v$Version"
$sign = Join-Path $PSScriptRoot 'target\release\rustcord-sign.exe'
if (-not (Test-Path $sign)) { throw "rustcord-sign isn't built: run build-installer.cmd first." }

$isDraft = gh release view $tag -R $repo --json isDraft --jq .isDraft
if ($LASTEXITCODE -ne 0) { throw "There's no release $tag." }
if ($isDraft -ne 'true') { throw "$tag is already published, so it can't take files any more." }

# The commit this version's tag is on here. (A file and its checksum both come from the draft:
# whoever can change the one can change the other. What GitHub says it built, they can't.)
$commit = git -C $PSScriptRoot rev-parse "$tag^{commit}"
if ($LASTEXITCODE -ne 0) { throw "There's no tag $tag on this PC." }

$out = Join-Path $PSScriptRoot "dist\$tag-downloads"
New-Item -ItemType Directory -Force $out | Out-Null
$files = @(
    "RustCordSetup-$Version-arm64.exe"
    "RustCord-$Version-linux-x86_64.tar.gz"
    "RustCord-$Version-linux-aarch64.tar.gz"
    "RustCord-$Version-macos-universal.dmg"
)
foreach ($file in $files) {
    Write-Host "Checking the draft for $file and $file.sha256"
    gh release download $tag -R $repo -D $out --clobber -p $file -p "$file.sha256"
    if ($LASTEXITCODE -ne 0) { throw "Wait for the Windows ARM64, Linux x86_64 and aarch64, and macOS builds. Couldn't download $file and $file.sha256." }
    $path = Join-Path $out $file
    $expected = ((Get-Content (Join-Path $out "$file.sha256") -Raw) -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash $path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected -ne $actual) { throw "$file doesn't match its published checksum." }
    gh attestation verify $path -R $repo --source-ref "refs/tags/$tag" --source-digest $commit --deny-self-hosted-runners
    if ($LASTEXITCODE -ne 0) { throw "GitHub doesn't confirm that it built $file from $tag as it is here ($commit)." }
    & $sign sign $path $Version
    if ($LASTEXITCODE -ne 0) { throw "rustcord-sign couldn't sign $file." }
    gh release upload $tag -R $repo "$path.sig" --clobber
    if ($LASTEXITCODE -ne 0) { throw "Couldn't attach $file.sig." }
    Write-Host "Signed and attached $file.sig"
}
