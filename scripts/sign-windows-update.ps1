param(
  [string]$Exe,
  [switch]$Init,
  [string]$KeyPath = "$env:LOCALAPPDATA\Lampa-Rust\signing\windows-x64.dpapi"
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$root = Split-Path $PSScriptRoot -Parent
$public = Join-Path $root 'src-tauri\src\windows-update.pub'
$scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
if ($Init) {
  if ((Test-Path $KeyPath) -or (Test-Path $public)) { throw 'Signing key already exists' }
  $pair = node -e "const {generateKeyPairSync}=require('node:crypto'); const p=generateKeyPairSync('ed25519');console.log(JSON.stringify({key:p.privateKey.export({format:'der',type:'pkcs8'}).toString('base64'),pub:Buffer.from(p.publicKey.export({format:'jwk'}).x,'base64url').toString('hex')}))" | ConvertFrom-Json
  if ($LASTEXITCODE -or !$pair.key -or !$pair.pub) { throw 'Key generation failed' }
  $encrypted = [Security.Cryptography.ProtectedData]::Protect([Convert]::FromBase64String($pair.key),$null,$scope)
  New-Item -ItemType Directory -Force -Path (Split-Path $KeyPath -Parent) | Out-Null
  [IO.File]::WriteAllBytes($KeyPath,$encrypted)
  Set-Content $public $pair.pub -Encoding ascii
  return
}
if (!$Exe) { throw 'Specify release executable with -Exe' }
$file = (Resolve-Path -LiteralPath $Exe).Path
$version = (Get-Content "$root\src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json).version
$hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLowerInvariant()
$payload = "Lampa-Rust/windows-x64/$version/$hash"
$key = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($KeyPath),$null,$scope)
try {
  $sig = [Convert]::ToBase64String($key) | node -e "const c=require('node:crypto');const k=c.createPrivateKey({key:Buffer.from(require('fs').readFileSync(0,'utf8').trim(),'base64'),format:'der',type:'pkcs8'});const pub=Buffer.from(c.createPublicKey(k).export({format:'jwk'}).x,'base64url').toString('hex');if(pub!==process.argv[2])process.exit(1);console.log(c.sign(null,Buffer.from(process.argv[1]),k).toString('hex'))" $payload (Get-Content $public -Raw).Trim()
  if ($LASTEXITCODE -or !$sig) {throw 'Signing failed'}
  @{version=$version;sha256=$hash;signature=$sig} | ConvertTo-Json | Set-Content -Encoding ascii (Join-Path (Split-Path $file -Parent) 'lampa-windows-x64.json')
} finally {
  [Array]::Clear($key,0,$key.Length)
}
