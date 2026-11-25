param(
    [ValidateSet('la-fcc-probe','la-fcc-check','la-fp-check','la-fp-probe','la-disk-suite','disk-suite','la-pci-check','la-pci-probe','la-user-check','la-user-probe','smoke','contest-boot','readv-check','ltp-readv','positioned-vector-check','positioned-probe','positioned-check','ltp-positioned-vector','ltp-positioned','times-probe','times-check','exec-probe','exec-accept','exec-check','ltp-nofile','nofile-check','random-check','ltp-random','job-boot','job-check','shared-probe','shared-check','ownership-check','ltp-probe','abi-check','abi-probe','fp-check','fp-probe','pipe-check','pipe-probe','root-accept','persistent-check','root-basic','writable-check','writable-probe','vfs-check','ramfs-delivery','ramfs-check','smp-probe','candidate-check','thread-core','thread-probe','thread-check','format','resume-check','resume-probe','process-check','process-probe','fd-probe','fd-check','fd-baseline','interpreter-analysis','vm-core','vm-check','vm-probe','elf-chain','elf-check','metadata-probe','metadata-check','metadata-accept','platform-probe','platform-inspect','basic-baseline','delivery-check','check','build')]
    [string]$Task = 'resume-check',
    [ValidatePattern('^run\.[a-f0-9]{8}$')]
    [string]$RecoverRun,
    [switch]$RepackEvidence,
    [ValidatePattern('^run\.[a-f0-9]{8}$')]
    [string]$AssetRun,
    [string]$ProjectPath = (Get-Location).Path
)
# Optional Windows transport when WSL process startup is unavailable. Same
# project/config/host verification, fixed image and resource profile. Never
# changes WSL state, SSH configuration or original key permissions.
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $ProjectPath
$projectPhysical = (Resolve-Path -LiteralPath '.').ProviderPath
if (!(Test-Path AGENTS.md) -or !(Test-Path scripts/remote.sh)) { throw 'Not the authorized project root' }
$taskMap = @{
    'la-fcc-probe' = 'bash scripts/la-fcc-probe.sh && make all'
    'la-fcc-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/la-fcc-probe.sh && bash scripts/la-fp-probe.sh && bash scripts/la-user-probe.sh && make all'
    'la-fp-probe' = 'bash scripts/la-fp-probe.sh && make all'
    'la-fp-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/la-fp-probe.sh && bash scripts/fp-probe.sh && bash scripts/la-user-probe.sh && make all'
    'la-disk-suite' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features disk-suite -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features disk-suite -- -D warnings && bash scripts/la-disk-suite.sh && make all'
    'disk-suite' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features disk-suite -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features disk-suite -- -D warnings && bash scripts/disk-suite.sh && make all'
    'la-pci-check' = 'make check && make check-virtio && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features virtio-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features block-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features block-budget -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features block-timeout -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features ext4-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features ext4-file-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features virtio-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features block-budget -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features block-timeout -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features ext4-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features ext4-file-probe -- -D warnings && bash scripts/la-pci-probe.sh && bash scripts/block-probe.sh && bash scripts/virtio-probe.sh && make all'
    'la-pci-probe' = 'bash scripts/la-pci-probe.sh && make all'
    'la-user-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features user-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features user-elf -- -D warnings && bash scripts/la-user-probe.sh && bash scripts/probe-user.sh && make all'
    'la-user-probe' = 'bash scripts/la-user-probe.sh && make all'
    'smoke' = 'make smoke'
    'readv-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/readv-probe.sh && bash scripts/pipe-probe.sh && bash scripts/positioned-vector-probe.sh && bash scripts/fd-probe.sh && make all'
    'ltp-readv' = 'bash scripts/ltp-probe.sh readv'
    'positioned-vector-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/positioned-vector-probe.sh && bash scripts/positioned-probe.sh && bash scripts/writable-probe.sh && make all'
    'positioned-probe' = 'bash scripts/positioned-probe.sh && make all'
    'positioned-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/positioned-probe.sh && bash scripts/writable-probe.sh && bash scripts/shared-probe.sh && bash scripts/fd-probe.sh && bash scripts/pipe-probe.sh && make all'
    'ltp-positioned-vector' = 'bash scripts/ltp-probe.sh positioned-vector'
    'ltp-positioned' = 'bash scripts/ltp-probe.sh positioned'
    'times-probe' = 'bash scripts/times-probe.sh && make all'
    'times-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/times-probe.sh && bash scripts/exec-probe.sh && bash scripts/job-probe.sh && bash scripts/abi-probe.sh && bash scripts/fp-probe.sh && make all'
    'exec-probe' = 'bash scripts/exec-probe.sh && make all'
    'exec-accept' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/exec-probe.sh && bash scripts/nofile-probe.sh && bash scripts/abi-probe.sh && bash scripts/job-probe.sh && bash scripts/fp-probe.sh && make all && bash scripts/platform-probe.sh && bash scripts/ltp-probe.sh'
    'exec-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/exec-probe.sh && bash scripts/nofile-probe.sh && bash scripts/abi-probe.sh && bash scripts/job-probe.sh && bash scripts/fp-probe.sh && make all'
    'nofile-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/nofile-probe.sh && bash scripts/abi-probe.sh && bash scripts/fd-probe.sh && bash scripts/pipe-probe.sh && bash scripts/job-probe.sh && make all'
    'random-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/random-probe.sh && bash scripts/abi-probe.sh && bash scripts/job-probe.sh && bash scripts/fp-probe.sh && make all'
    'job-boot' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/job-probe.sh && bash scripts/abi-probe.sh && bash scripts/contest-boot.sh && bash scripts/disk-suite.sh && make all'
    'job-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/job-probe.sh && bash scripts/process-probe.sh && bash scripts/shared-probe.sh && bash scripts/abi-probe.sh && bash scripts/fp-probe.sh && make all'
    'shared-probe' = 'bash scripts/shared-probe.sh && bash scripts/vm-probe.sh && bash scripts/probe-user.sh && bash scripts/process-probe.sh && make all'
    'shared-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/shared-probe.sh && bash scripts/vm-probe.sh && bash scripts/probe-user.sh && bash scripts/process-probe.sh && make all'
    'ownership-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/ownership-probe.sh && bash scripts/abi-probe.sh && bash scripts/pipe-probe.sh && bash scripts/fd-probe.sh && bash scripts/fp-probe.sh && make all'
    'ltp-probe' = 'bash scripts/ltp-probe.sh'
    'ltp-random' = 'bash scripts/ltp-probe.sh random'
    'ltp-nofile' = 'bash scripts/ltp-probe.sh nofile'
    'abi-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/abi-probe.sh && bash scripts/pipe-probe.sh && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/fp-probe.sh && bash scripts/process-probe.sh && make all'
    'abi-probe' = 'bash scripts/abi-probe.sh && make all'
    'fp-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/fp-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/pipe-probe.sh && bash scripts/probe-user.sh && make all'
    'fp-probe' = 'bash scripts/fp-probe.sh && make all'
    'pipe-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/pipe-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/thread-probe.sh && bash scripts/fd-probe.sh && make all'
    'pipe-probe' = 'bash scripts/pipe-probe.sh && make all'
    'root-accept' = 'bash scripts/root-accept.sh'
    'persistent-check' = 'python3 -m unittest discover -s tests/regression -v && make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest,writable-root -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest,writable-root -- -D warnings && bash scripts/persistent-probe.sh && make all'
    'root-basic' = 'env FEATURES=contest,writable-root bash scripts/basic-baseline.sh'
    'writable-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest,writable-tmp -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest,writable-tmp -- -D warnings && bash scripts/writable-probe.sh && bash scripts/fd-probe.sh && bash scripts/metadata-probe.sh && bash scripts/vm-probe.sh && make all'
    'writable-probe' = 'bash scripts/writable-probe.sh && make all'
    'vfs-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features ramfs-probe && bash scripts/ramfs-probe.sh && bash scripts/fd-probe.sh && bash scripts/metadata-probe.sh && bash scripts/vm-probe.sh && bash scripts/elf-chain-probe.sh && bash scripts/basic-baseline.sh'
    'ramfs-delivery' = 'python3 -m unittest discover -s tests/regression -v && bash scripts/check-delivery.sh ramfs'
    'ramfs-check' = 'python3 scripts/prepare-vendor.py && cargo +nightly-2025-05-20 generate-lockfile --config config/cargo.toml --offline && make check && cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features ramfs-probe && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features ramfs-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features ramfs-probe -- -D warnings && bash scripts/ramfs-probe.sh && make all'
    'smp-probe' = 'env QEMU_SMP=2 MEMORY=2G bash scripts/platform-probe.sh'
    'candidate-check' = 'python3 -m unittest discover -s tests/regression -v && bash scripts/check-delivery.sh platform'
    'contest-boot' = 'bash scripts/contest-boot.sh'
    'thread-core' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/probe-user.sh && make all'
    'thread-probe' = 'bash scripts/thread-probe.sh && make all'
    'thread-check' = 'bash scripts/thread-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/vm-probe.sh && bash scripts/basic-baseline.sh'
    'format' = 'cargo +nightly-2025-05-20 fmt --all'
    'resume-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/resume-probe.sh && python3 scripts/regression.py --group core && bash scripts/probe-user.sh && make all'
    'resume-probe' = 'bash scripts/resume-probe.sh && make all'
    'process-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && python3 scripts/regression.py clone exit fork wait waitpid yield && python3 scripts/regression.py --group core && bash scripts/probe-user.sh && make all'
    'platform-inspect' = 'bash scripts/platform-inspect.sh'
    'platform-probe' = 'bash scripts/platform-probe.sh'
    'metadata-accept' = 'bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh'
    'vm-probe' = 'bash scripts/vm-probe.sh && make all'
    'vm-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/probe-user.sh && bash scripts/vm-probe.sh && bash scripts/elf-chain-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh'
    'interpreter-analysis' = 'bash scripts/interpreter-analysis.sh'
    'vm-core' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/probe-user.sh && make all'
    'elf-chain' = 'cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/elf-chain-probe.sh && make all'
    'elf-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/elf-chain-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && python3 scripts/regression.py --group core && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh'
    'metadata-probe' = 'bash scripts/metadata-probe.sh && make all'
    'metadata-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh'
    'fd-baseline' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh'
    'fd-check' = 'make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/fd-probe.sh && make all'
    'fd-probe' = 'bash scripts/fd-probe.sh && make all'
    'process-probe' = 'bash scripts/process-probe.sh && make all'
    'basic-baseline' = 'bash scripts/basic-baseline.sh'
    'delivery-check' = 'python3 -m unittest discover -s tests/regression -v && bash scripts/check-delivery.sh'
    'check' = 'make check'
    'build' = 'make all'
}
if (!$taskMap.ContainsKey($Task)) { throw 'Task has no fixed command' }
$taskText = $taskMap[$Task]
if ($RepackEvidence -and !$RecoverRun) { throw 'Evidence repack requires the exact original run' }
$values = @{}
foreach ($line in Get-Content config/remote.env) {
    if ($line -match '^\s*(GENSOKYO_[A-Z_]+)\s*=\s*(.+?)\s*$') {
        $values[$matches[1]] = $matches[2].Trim().Trim([char]39,[char]34)
    }
}
$target = $values['GENSOKYO_SSH_TARGET']
$portValue = if ($values.ContainsKey('GENSOKYO_SSH_PORT')) { $values['GENSOKYO_SSH_PORT'] } else { '22' }
$remoteRelative = if ($values.ContainsKey('GENSOKYO_REMOTE_ROOT')) { $values['GENSOKYO_REMOTE_ROOT'] } else { 'Competition/Gensokyo' }
if (!$target -or $target.StartsWith('-') -or $target -match '\s' -or $portValue -notmatch '^\d+$') { throw 'Invalid existing connection configuration' }
if ($remoteRelative -notmatch '^[a-zA-Z0-9_-]+(/[a-zA-Z0-9_-]+)*$') { throw 'Invalid existing project root' }
if (($values.ContainsKey('GENSOKYO_CPUS') -and $values['GENSOKYO_CPUS'] -ne '8') -or ($values.ContainsKey('GENSOKYO_MEMORY') -and $values['GENSOKYO_MEMORY'] -ne '16g')) { throw 'Native fallback requires the authorized 8CPU/16GiB profile' }
$projectUnix = $projectPhysical.Replace('\','/')
if ($projectUnix -notmatch '^//wsl\.localhost/([^/]+)/home/([^/]+)/') { throw 'Native fallback needs the authorized WSL home workspace' }
$wslPrefix = '//wsl.localhost/' + $matches[1]
$wslHome = $wslPrefix + '/home/' + $matches[2]
$profilePath = $wslHome + '/.ssh/config'
$knownPath = $wslHome + '/.ssh/known_hosts'
$image = 'docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58'
$officialAssetHash = '2b59aee4d26681b2d78a8faa615ac216f723a8ea157544e7867bbc8c77aac087'
$officialAsset = Join-Path $projectPhysical 'tests-artifacts/platform/pre-20250615/sdcard-rv.img.xz'
if ($Task -in @('ltp-readv','ltp-positioned-vector','ltp-positioned','exec-accept','ltp-nofile','ltp-random','ltp-probe','platform-probe','platform-inspect','candidate-check','smp-probe') -and !$RecoverRun -and !$AssetRun) {
    if (!(Test-Path -LiteralPath $officialAsset) -or (Get-Item -LiteralPath $officialAsset).Length -ne 284247048) { throw 'Pinned official RV asset missing or wrong size' }
    if ((Get-FileHash -LiteralPath $officialAsset -Algorithm SHA256).Hash.ToLowerInvariant() -ne $officialAssetHash) { throw 'Official RV release digest mismatch' }
}
$runName = if ($RecoverRun) { $RecoverRun } else { 'run.' + [guid]::NewGuid().ToString('N').Substring(0,8) }
$resultDir = Join-Path $projectPhysical ('logs/remote/' + $runName)
if (!(Test-Path -LiteralPath $resultDir)) { New-Item -ItemType Directory -Path $resultDir | Out-Null }
$tempRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\'
$leaseFolder = [IO.Path]::GetFullPath((Join-Path $tempRoot ('GensokyoSSH.' + [guid]::NewGuid().ToString('N'))))
if (!$leaseFolder.StartsWith($tempRoot + 'GensokyoSSH.',[StringComparison]::OrdinalIgnoreCase)) { throw 'Invalid private lease path' }
$leaseKey = Join-Path $leaseFolder 'identity'
$archive = Join-Path $leaseFolder 'source.tar.gz'
$download = Join-Path $leaseFolder 'result.tar.gz'
$taskStatus = $null
$fetchStatus = 1
$archiveHash = ''
$remoteRun = ''
$overall = 1
try {
    # This private directory is checked before any credential bytes are put
    # there. The original UNC file's ACL is never copied or changed.
    New-Item -ItemType Directory -Path $leaseFolder | Out-Null
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true,$false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid,'FullControl','ContainerInherit,ObjectInherit','None','Allow'))
    Set-Acl -LiteralPath $leaseFolder -AclObject $acl
    $actual = Get-Acl -LiteralPath $leaseFolder
    if (!$actual.AreAccessRulesProtected -or $actual.GetOwner([Security.Principal.SecurityIdentifier]).Value -ne $sid.Value) { throw 'Private lease ACL verification failed' }
    foreach ($entry in $actual.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])) {
        if ($entry.IdentityReference.Value -ne $sid.Value) { throw 'Private lease grants another identity access' }
    }
    function Invoke-Native([scriptblock]$Action) {
        $prev = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try { & $Action } finally { $ErrorActionPreference = $prev }
    }
    Invoke-Native { & ssh.exe -G -o RequestTTY=no -F $profilePath -p $portValue $target 1> "$resultDir/ssh-config.private" 2> "$resultDir/client.private.err" }
    if ($LASTEXITCODE -ne 0) { throw 'Existing SSH profile resolution failed' }
    $identity = $null
    foreach ($line in Get-Content "$resultDir/ssh-config.private") {
        if ($line -match '^identityfile (.+)$') {
            $candidate = $matches[1].Trim([char]34)
            if ($candidate.StartsWith('~/')) { $candidate = $wslHome + '/' + $candidate.Substring(2) }
            elseif ($candidate.StartsWith('/home/')) { $candidate = $wslPrefix + $candidate }
            elseif ($candidate -match '^/mnt/([a-z])/(.*)$') { $candidate = $matches[1].ToUpper() + ':/' + $matches[2] }
            if (Test-Path -LiteralPath $candidate) { $identity = $candidate; break }
        }
    }
    if (!$identity) { throw 'Original configured identity unavailable' }
    $keyBytes = [IO.File]::ReadAllBytes($identity)
    $headerEnd = [Array]::IndexOf($keyBytes,[byte]10)
    if ($headerEnd -lt 1 -or $headerEnd -gt 80 -or ![Text.Encoding]::ASCII.GetString($keyBytes,0,$headerEnd).Contains('PRIVATE KEY-----')) { throw 'Configured identity is not a private key file' }
    [IO.File]::WriteAllBytes($leaseKey,$keyBytes)
    [Array]::Clear($keyBytes,0,$keyBytes.Length)
    $common = @('-F',$profilePath,'-o',"UserKnownHostsFile=$knownPath",'-o','BatchMode=yes','-o','IdentitiesOnly=yes','-o','StrictHostKeyChecking=yes','-o','UpdateHostKeys=no','-o','ForwardAgent=no','-o','ClearAllForwardings=yes','-o','ControlMaster=no','-o','ControlPath=none','-o','ConnectTimeout=10','-o','RequestTTY=no','-i',$leaseKey)
    $sshArgs = $common + @('-T','-p',$portValue)
    $scpArgs = $common + @('-P',$portValue,'-q')
    function Invoke-ProjectSsh([string]$Command,[string]$OutputPath) {
        Invoke-Native { & ssh.exe @sshArgs $target $Command 1> $OutputPath 2>> "$resultDir/client.private.err" }
        if ($LASTEXITCODE -ne 0) { throw 'Project SSH command failed; retained private diagnostics' }
    }
    Invoke-ProjectSsh "mkdir -p '$remoteRelative/runs' '$remoteRelative/cache/target' && cd '$remoteRelative' && pwd -P" "$resultDir/root.private"
    $remoteRoot = (Get-Content "$resultDir/root.private" -Raw).Trim()
    if ($remoteRoot -notmatch '^/[a-zA-Z0-9_/-]+$') { throw 'Unexpected canonical remote root' }
    $remoteRun = "$remoteRoot/runs/$runName"
    $baseCommit = (& git rev-parse HEAD 2>$null)
    $dirty = [bool](& git status --porcelain --untracked-files=all 2>$null)
    if ($RecoverRun) {
        # Inspect and fetch this exact original job; never rerun its driver.
        Invoke-ProjectSsh "cd '$remoteRun' && sha256sum source.tar.gz && cat task.status" "$resultDir/recovered-status.log"
        $recovered = Get-Content "$resultDir/recovered-status.log"
        $archiveHash = ($recovered[0] -split '\s+')[0]
        if ($archiveHash -notmatch '^[a-f0-9]{64}$') { throw 'Original source digest unavailable' }
        Invoke-ProjectSsh "cat '$remoteRun/driver.sh'" "$resultDir/recovered-driver.log"
        if (!(Get-Content "$resultDir/recovered-driver.log" -Raw).Contains("-lc '$taskText' 2>&1")) { throw 'Recovery task differs from original driver' }
        Write-Output "Recovering original native snapshot: $runName (no execution)"
        if ($RepackEvidence) {
            $repack = @'
set -euo pipefail
cd '__RUN__'
test -f task.status
grep -Eq '^[0-9]+$' task.status
docker run --rm --pull=never --network=none --cpus=8 --memory=16g --pids-limit=512 -v '__RUN__:/work:ro' -w /work --entrypoint /bin/bash '__IMAGE__' -lc 'set -euo pipefail; items=(task.log task.status Cargo.lock Cargo.toml); for p in logs kernel-rv kernel-la; do if test -e "$p"; then items+=("$p"); fi; done; if test "__MODE__" = format; then items+=(kernel/src); fi; find "${items[@]}" -type f -print0 | tar --null -T - -czf -' > result.recovered.tar.gz
'@
            $repack=$repack.Replace('__RUN__',$remoteRun).Replace('__IMAGE__',$image).Replace('__MODE__',$Task)
            Invoke-ProjectSsh $repack "$resultDir/repack.log"
        }
    } else {
    Invoke-ProjectSsh "mkdir '$remoteRun'" "$resultDir/prepare.log"
    Write-Output "Native source snapshot: $runName"
    $tarArgs = @('--exclude=.git','--exclude=target','--exclude=logs','--exclude=kernel-rv','--exclude=kernel-la','--exclude=config/remote.env','--exclude=tests-artifacts/official-basic/out','--exclude=tests-artifacts/platform','--exclude=*.img','--exclude=*.img.gz','--exclude=*.img.xz','-czf',$archive,'.')
    & tar.exe @tarArgs *> "$resultDir/archive.log"
    if ($LASTEXITCODE -ne 0) { throw 'Native source archive failed' }
    & tar.exe -tzf $archive 1> "$resultDir/archive.list" 2>> "$resultDir/archive.log"
    if ($LASTEXITCODE -ne 0) { throw 'Source archive inventory failed' }
    foreach ($member in Get-Content "$resultDir/archive.list") {
        if ($member -match '(^|/)\.git(/|$)|(^|/)logs(/|$)|(^|/)config/remote\.env$|(^|/)tests-artifacts/platform(/|$)|(^|/)kernel-(rv|la)$|\.img(\.gz|\.xz)?$') { throw 'Excluded data present in source archive' }
    }
    $archiveHash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLower()
    Invoke-Native { & scp.exe @scpArgs $archive ("{0}:{1}/source.tar.gz" -f $target,$remoteRun) 1> "$resultDir/upload.log" 2>> "$resultDir/client.private.err" }
    if ($LASTEXITCODE -ne 0) { throw 'Source upload failed; no task was launched' }
    Invoke-ProjectSsh "cd '$remoteRun' && printf '%s  source.tar.gz\n' '$archiveHash' | sha256sum -c - && tar -xzf source.tar.gz --touch" "$resultDir/extract.log"
    if ($Task -in @('ltp-readv','ltp-positioned-vector','ltp-positioned','exec-accept','ltp-nofile','ltp-random','ltp-probe','platform-probe','platform-inspect','candidate-check','smp-probe')) {
        # Public, pinned data only. Separate from source and credentials;
        # validate both ends before any driver can execute. Keep the original.
        if ($AssetRun) {
            $originalAsset = "$remoteRoot/runs/$AssetRun/official-rv.img.xz"
            Invoke-ProjectSsh "test -f '$originalAsset' && test ! -L '$originalAsset' && printf '%s  %s\n' '$officialAssetHash' '$originalAsset' | sha256sum -c - && ln '$originalAsset' '$remoteRun/official-rv.img.xz'" "$resultDir/asset-upload.log"
        } else {
            Invoke-Native { & scp.exe @scpArgs $officialAsset ("{0}:{1}/official-rv.img.xz" -f $target,$remoteRun) 1> "$resultDir/asset-upload.log" 2>> "$resultDir/client.private.err" }
            if ($LASTEXITCODE -ne 0) { throw 'Official asset upload failed; no task launched' }
        }
        Invoke-ProjectSsh "cd '$remoteRun' && printf '%s  official-rv.img.xz\n' '$officialAssetHash' | sha256sum -c -" "$resultDir/asset-verified.log"
    }
    $driver = @'
set -uo pipefail
cd '__RUN__' || exit 2
docker run --rm --pull=never --network=none --cpus=8 --memory=16g --pids-limit=512 -v '__RUN__:/work' -v '__CACHE__:/target' -e CARGO_TARGET_DIR=/target -w /work --entrypoint /bin/bash '__IMAGE__' -lc '__TASK__' 2>&1 | tee task.log
task_status=${PIPESTATUS[0]}
printf '%s\n' "$task_status" > task.status
items=(task.log task.status Cargo.lock Cargo.toml)
for p in logs kernel-rv kernel-la; do if test -e "$p"; then items+=("$p"); fi; done
if test '__MODE__' = format; then items+=(kernel/src); fi
# Regular files only: never restore a result symlink into the local tree.
find "${items[@]}" -type f -print0 | tar --null -T - -czf result.tar.gz || exit 3
'@
    $driver = $driver.Replace('__RUN__',$remoteRun).Replace('__CACHE__',"$remoteRoot/cache/target").Replace('__IMAGE__',$image).Replace('__TASK__',$taskText).Replace('__MODE__',$Task)
    # Upload a fixed driver; interpolate only validated snapshot paths.
    $driverPath = Join-Path $leaseFolder 'driver.sh'
    [IO.File]::WriteAllText($driverPath,($driver.Replace("`r`n","`n") + "`n"),[Text.UTF8Encoding]::new($false))
    Invoke-Native { & scp.exe @scpArgs $driverPath ("{0}:{1}/driver.sh" -f $target,$remoteRun) 1> "$resultDir/driver-upload.log" 2>> "$resultDir/client.private.err" }
    if ($LASTEXITCODE -ne 0) { throw 'Fixed driver upload failed; no task was launched' }
    Invoke-ProjectSsh "bash '$remoteRun/driver.sh'" "$resultDir/driver.log"
    }
    $resultArchive = if ($RepackEvidence) {'result.recovered.tar.gz'} else {'result.tar.gz'}
    Invoke-Native { & scp.exe @scpArgs ("{0}:{1}/{2}" -f $target,$remoteRun,$resultArchive) $download 1> "$resultDir/download.log" 2>> "$resultDir/client.private.err" }
    if ($LASTEXITCODE -ne 0) { throw 'Result fetch failed; original task must be inspected, not replayed' }
    & tar.exe -tzf $download 1> "$resultDir/result.list" 2>> "$resultDir/archive.log"
    if ($LASTEXITCODE -ne 0) { throw 'Result inventory failed' }
    foreach ($member in Get-Content "$resultDir/result.list") {
        if ($member.StartsWith('/') -or $member -match '(^|/)\.\.(/|$)|^[a-zA-Z]:' -or $member -notmatch '^(logs(/|$)|kernel/src(/|$)|(Cargo.lock|Cargo.toml|kernel-rv|kernel-la|task.log|task.status)$)') { throw 'Unexpected result member' }
    }
    & tar.exe -xzf $download -C $resultDir *> "$resultDir/result-extract.log"
    if ($LASTEXITCODE -ne 0) { throw 'Result extraction failed' }
    $fetchStatus = 0
    $statusText = (Get-Content "$resultDir/task.status" -Raw).Trim()
    if ($statusText -notmatch '^\d+$') { throw 'Invalid original task status' }
    $taskStatus = [int]$statusText
    $overall = $taskStatus
    Get-Content "$resultDir/task.log" -Tail 14
} finally {
    try {
    $lines = @("Transport: native SSH fallback (same configuration)","Image: $image","Task: $taskText","Status: $overall","Task status: $taskStatus","Evidence fetch status: $fetchStatus","Remote snapshot: $remoteRun","Base commit: $baseCommit","Worktree dirty: $dirty","Source archive SHA256: $archiveHash")
    [IO.File]::WriteAllLines((Join-Path $resultDir 'run.txt'),$lines,[Text.UTF8Encoding]::new($false))
    } finally {
    if ($null -ne $keyBytes) { [Array]::Clear($keyBytes,0,$keyBytes.Length) }
    # Verify exact, newly created lease paths; do not use recursive deletion.
    foreach ($name in @('identity','source.tar.gz','result.tar.gz','driver.sh')) {
        $ownFile = Join-Path $leaseFolder $name
        if (Test-Path -LiteralPath $ownFile) { Remove-Item -LiteralPath $ownFile -Force }
    }
    if (Test-Path -LiteralPath $leaseFolder) { Remove-Item -LiteralPath $leaseFolder -Force }
    Write-Output ('Private temporary lease removed: ' + !(Test-Path -LiteralPath $leaseFolder))
    Write-Output "Native result: $runName task=$taskStatus fetch=$fetchStatus overall=$overall"
    }
}
exit $overall
