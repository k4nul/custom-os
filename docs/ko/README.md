# custom-os 한국어 안내

`custom-os`는 타입이 지정된 설정, 재사용 가능한 프로필과 정적 모듈 그래프로
작고 부팅 가능한 연구용 운영체제를 만드는 Rust 프레임워크입니다. 현재
0.2.0 명령·계약 표면은 외부 모듈 소스 검증, 결정적 잠금, 오프라인 캐시,
재현성 비교와 공급망 증거를 포함합니다.

## 빠른 시작

저장소는 `nightly-2026-07-20`과 필요한 bare-metal/UEFI 대상을 고정합니다.
Rustup, Git, x86_64 QEMU와 OVMF를 준비한 뒤 저장소 루트에서 시작합니다.

```bash
export CUSTOM_OS_FRAMEWORK_ROOT="$(pwd)"
cargo install --path crates/custom-os-cli --locked
cargo xtask doctor

mkdir ../custom-os-work && cd ../custom-os-work
custom-os new my-os --display-name MyOS --vendor example-org
cd my-os
custom-os profile use developer
custom-os module lock
custom-os graph --format text
custom-os build --locked
custom-os test --require-qemu
```

QEMU/OVMF가 없으면 호스트 개발은 가능하지만 부팅 성공을 증명하지는 못합니다.
`doctor`는 패키지를 설치하거나 `sudo`를 실행하지 않습니다.

## 주요 기능

- 엄격한 schema 2 `custom-os.toml`, 프로필 병합과 결정적 정적 모듈 그래프
- `new`, `doctor`, `profile`, `module`, `graph`, `build`, `run`, `test`,
  `migrate`, `docs` 명령
- 경로 및 정규화된 HTTPS Git 외부 모듈, 커밋 잠금과 콘텐츠 캐시
- `--locked`, `--offline`, `--reproducible` 빌드 모드
- `minimal`, `developer`, `agentic` 프로필과 외부 모듈 예제
- UEFI 이미지, CycloneDX SBOM, 산출물 매니페스트와 체크섬 생성

## 설정과 안전 경계

초기 대상은 `x86_64-unknown-none`, UEFI와 QEMU입니다. Linux 호환 계층,
POSIX 완성형 OS, 범용 하드웨어 플랫폼 또는 동적 모듈 로더가 아닙니다. 모든
선택 모듈은 하나의 권한 있는 커널 이미지에 정적으로 링크됩니다.

외부 모듈에는 샌드박스가 없습니다. 검토하지 않은 모듈을 선택하면 그 빌드
입력과 커널 코드가 신뢰 컴퓨팅 기반에 들어갑니다. 잠금, 체크섬, SBOM과
OIDC 증명은 식별과 감사에는 도움이 되지만 코드 안전성을 증명하지 않습니다.
기본 소스 정책은 빌드 스크립트, proc macro, 네이티브 링크, 생성 코드와
외부 `unsafe` 코드를 거부합니다. 정책을 완화하기 전에 별도 검토가 필요합니다.

소스 설정은 프로젝트에 두고 생성 상태는 `.custom-os/`에 둡니다. 이 생성
디렉터리를 직접 편집하거나 커밋하지 마세요.

## 검증

문서와 관리 파일 변경에는 다음 검사가 적용됩니다.

```bash
python3 scripts/validate-management.py
python3 scripts/check-doc-links.py
git diff --check
```

호스트 계층은 다음 명령으로 검증합니다.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
```

호스트 테스트나 이미지 파일만으로는 펌웨어 부팅을 증명할 수 없습니다.
부팅 증거에는 설정된 모든 직렬 마커, 제한 시간과 QEMU 호스트 종료 상태
`33`이 필요합니다.

전체 명령 표면과 증거 구분은 [원본 README](../../README.md)를 참고하세요.
