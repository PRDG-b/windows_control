# windows_control 프로젝트 규칙 및 현재 단계 (`GEMINI.md`)

> 최종 갱신: 2026-12-01 | 기준 설계서: [docs/rpi_actuator_design.md](docs/rpi_actuator_design.md) (`RPI-ACT-SDD-001` v1.0) | 현황 추적: [STATUS.md](STATUS.md)

## 1. 문서 기준 및 우선순위

- **최우선 설계 기준**: [docs/rpi_actuator_design.md](docs/rpi_actuator_design.md) (`RPI-ACT-SDD-001` v1.0, 독립형 PC/HMI 제어 장치 개발 설계서).
- **현황 및 진행 추적**: 프로젝트의 현재 단계(초기 구축 단계), 구현·미구현 현황, 검증 증적, 다음 개발 Step은 [STATUS.md](STATUS.md)에서 관리한다.
- **문서 규범 구분**: 설계서 내 항목은 **확정**(사용자 선택 요구사항), **권장**(검증 후 채택할 구현 상세), **검증**(실물·라이선스 확인 필요)으로 구분한다. `권장`·`검증` 항목을 사전 실증 없이 `확정` 사양처럼 간주하거나 구현을 단정하지 않는다. 설계서는 구현 및 시험 계획이며 실제 시험 성적서가 아니다.
- **기존 문서와의 관계**: `docs/2026-11-18-agent-design.md`, `docs/2026-11-13-feasibility.md`, `docs/exploration.md`, `docs/offline-validation.md` 등은 과거 분석·실험 기록으로 보존하되, 설계 방향·범위·규칙이 충돌할 경우 `docs/rpi_actuator_design.md`를 우선한다.

## 2. 프로젝트 목적 및 책임 경계

- **장치 정체성**: 대상 PC/HMI에 별도 소프트웨어를 설치하지 않고, Raspberry Pi 4 Model B(RAM 4GB, Raspberry Pi OS Lite 64-bit)의 HDMI 영상 캡처(UVC/V4L2)와 USB Gadget HID를 이용해 외부 시스템에 관찰·행동·검증 기능을 제공하는 **1:1 독립형 Sensor + Actuator 장치**.
- **책임 분리 (확정)**:
  - **장치 책임**: 인증·권한·Lease 관리, 명령 유효성 검사, 원자적 및 제한된 복합 HID 실행(순차·조건·제한적 재시도), 화면 관찰·ROI·변화 감지·안정화·Template 매칭·요청형 로컬 OCR, 취소 및 안전 중단, 증적·감사 저장, REST/SSE 및 `/mcp` Streamable HTTP 제공.
  - **외부 Agent 책임**: 작업 목표 수립, 행동 계획, UI 의미 해석, 위험 판단, 승인 요청, 최종 작업 성공(`task_success`) 판정.
- **명시적 제외 범위 (확정)**:
  - 중앙 Device Manager / Orchestrator (단, 선택적 Heartbeat·Metrics·로그 송신 인터페이스는 허용)
  - GUI Mapping 및 Interaction Graph, 로컬 LLM/VLM 행동 계획
  - 동적 Plugin 및 범용 Workflow DSL (고정 기능만 제공)
  - 범용 GPIO/PLC/로봇 제어, 다중 PC 제어, 자체 PCB 및 통신 반도체 개발
  - DB·이미지 자동/중앙 백업 (설정 파일 수동 백업만 제공)

## 3. 현재 단계 (2026-11-30 기준)

- **현재 마일스톤**: `RPI-ACT-SDD-001` v1.0 설계 확정 완료 → **착수 전 하드웨어 PoC·안전 검증 및 MVP 1 진입 단계**.
- **실장비 및 개발 환경 현황**:
  - `192.168.0.215` 네트워크에서 Raspberry Pi가 동작 중이며 제어 대상 PC와 연결되어 있다.
  - Pi의 `~/windows_control`에 개발 중인 소스코드가 위치해 있으며 Rust 셋업은 완료된 상태다.
  - 로컬 OCR 검증에 필요한 모델은 현재 설치되어 있지 않다.
- **당면 목표**:
  - 설계서의 책임 분리(장치 = Sensor + Actuator, 외부 Agent = 목표·계획·해석·판정)에 따라 **LangGraph 기반 외부 AI 에이전트를 개발하여 초기 워크플로를 구축하고 동작을 확인**한다.
- **현재 코드베이스 상태** (`Cargo.toml` 기준 `windows_control` v0.1.0, 단일 크레이트, Rust edition 2024):
  - **리팩토링·재활용 대상 자산**: `src/capture.rs`, `src/hid.rs`, `src/ocr.rs`, `src/execution.rs`, `src/validation.rs`, `src/replay.rs`, `src/screen.rs` 등 기존 단일 CLI 프로토타입 코드(착수 시 실제 품질 및 라이브러리 버전 점검 필요).
  - **이전 실험 모듈 (신규 아키텍처 코어 편입 제외)**: `src/exploration*.rs`, `src/visual_dom*.rs`, `src/agent.rs`는 새 설계의 제외 범위(GUI Mapping / Interaction Graph / 로컬 에이전트 탐색)에 해당하므로 신규 Runtime 코어로 확장하지 않는다.
  - **미구현 항목 (로드맵 예정)**:
    - Cargo Workspace 분리 (권장: `actuator-runtime`, `core`, `api`, `mcp`, `execution`, `hid`, `capture`, `observation`, `ocr`, `safety`, `storage`, `network`, `management`, `metrics`, `cli`)
    - Axum REST/SSE 및 `rmcp` Streamable HTTP MCP 서버, API Key/RBAC/TLS, Lease 제어
    - SQLite(`sqlx`) 영속 상태, Command Envelope, 제한 FIFO 큐, Step 상태 머신
    - 물리 중단 스위치 연동 및 잠금 영속화
    - Ring Buffer, ROI/변화 감지/안정화/Template, 경량 AI OCR 비교·적재
    - LTE/5G, Headscale, Failover/Failback, 오프라인 제한 실행
    - 관리 CLI/경량 Web UI, 설정·모델 관리, ARM64 Debian 패키지, 전용 OS 이미지, 업데이트/Rollback
- **개발 로드맵**:
  1. **선행**: 하드웨어 PoC(Pi 4 USB-C OTG/전원, 캡처, 물리 중단) 및 안전 검증 계획 수립
  2. **MVP 1 (현재 목표)**: 기존 Rust HID/Capture 리팩토링, USB Gadget, 좌표·한글 입력, 물리 중단, Mock 기반 단위 테스트(안전한 기본 입출력 확인)
  3. **MVP 2**: REST/MCP, 공통 Schema, Queue/Lease, SQLite, 상태 머신, API Key/TLS, 기본 안전 정책·증적
  4. **확장 1**: Ring Buffer, ROI, 변화 감지, Template, OCR 비교, SSE, 요청형 영상 스트리밍
  5. **확장 2**: LTE/5G, Headscale, Failover/Failback, 오프라인 제한 실행, 상세 안전 정책 및 장애 복구
  6. **현장 운영 1**: CLI/Web UI, 설정 관리, 모델 관리, 업데이트·Rollback, 진단, Metrics, Debian 패키지 및 OS 이미지
  7. **현장 운영 2**: 24시간 안정성, HIL, 장애·보안·물리 중단 시험, 실제 PC/HMI Pilot 및 운영 문서

## 4. 필수 설계 불변조건 및 안전·보안 규칙

- **입력 직렬화**: 일반 HID 입력은 단일 실행 경로에서 직렬화한다. 관찰은 병렬 수행할 수 있으나 행동 실행은 직렬 경로만 통과한다.
- **안전 우선순위 및 긴급 중단**: 안전 잠금, 물리 중단 스위치, 화면 유실, 관리자 회수는 일반 명령 및 `offline_allowed` 복합 행동보다 우선한다. 긴급 중단은 큐를 우회하여 대기·실행 중 작업을 취소하고 입력 해제를 시도하며 잠금을 영속화한다. 물리 스위치 활성 중에는 재개할 수 없다.
- **실행과 작업 성공의 분리**: `execution_status`와 `task_success`를 분리한다. 장치는 `verification_status`(`passed`/`failed`/`unknown`/`not_evaluated`)와 측정값·근거를 반환하며, `task_success` 판정은 외부 Agent에 위임한다.
- **재시작 시 자동 재생 금지**: 장치 재시작 시 기존 명령을 자동 실행하지 않는다. 입력 해제를 시도하고 불확실 상태를 기록한 뒤 외부 재관찰을 기다린다.
- **비멱등 HID 재실행 금지**: 실행 여부가 불명확한 비멱등 HID 입력은 재시도·자동 재실행하지 않는다. 물리 HID 전송과 DB 기록은 원자적 트랜잭션이 아니므로 `exactly-once`를 주장하지 않는다.
- **화면 세대(`screen_generation`) 및 화면 유실 차단**: 화면 유실·재연결·해상도 변경 시 `screen_generation`을 증가시키고 이전 세대 좌표 명령을 무효화한다. 화면 유실 상태에서는 입력 해제 등 안전 기능을 제외한 모든 일반 HID를 차단한다.
- **실행 직전 재검사와 Fail-Closed**: 모든 Step 실제 실행 직전 Lease 소유권·`screen_generation`·안전 정책을 재평가(권장)한다. 위험 승인 실패, 화면 상태 불확실, DB/파일 저장 오류(실행 기록 확보 불가), 자원 장애 시 신규 일반 행동을 차단한다.
- **단일 보안 경계**: REST와 MCP는 동일한 application service를 호출하며, API Key 인증(검증용 해시 보관 권장), RBAC(권장: Observer/Operator/Safety Operator/Admin 분리), 정책 검사를 우회할 수 없다. 관리 기능은 일반 MCP Tool에 노출하지 않는다.
- **민감정보 보호**: 비밀번호·PIN·API Key·개인키·민감 입력·OCR로 읽은 민감정보·원본 이미지 내용을 코드나 일반 로그에 남기지 않는다. `.secrets/llm_api_key` 등 인증 키 파일은 에이전트나 도구로 직접 조회·열람·출력하지 않는다.
- **안전 한계 명시**: 장치의 중단은 산업 설비의 인증된 비상 정지(E-Stop)나 PLC 안전 인터록을 대체하지 않는다. OCR/Template의 오탐·미탐을 안전 보증으로 간주하지 않는다.

## 5. 아키텍처·개발·실장비 작업 규칙

- **계층 및 의존 방향**: 단일 Rust Runtime 프로세스 + 기능별 Crate 구성을 목표로 하며, 의존 방향은 `API → core/application → execution → hardware 및 observation`으로 유지하고 `storage`와 `safety`는 공통 서비스로 주입한다. 설치·업데이트·USB Gadget 초기화는 별도 권한의 OS 서비스로 분리한다.
- **정적 테스트 대역 유지**: `Mock`과 `Replay` 구현은 테스트용 정적 인터페이스로 교체 가능하게 설계하고, 운영 환경에서 동적 Plugin을 허용하지 않는다.
- **실장비 및 작업 환경**:
  - 대상 Pi: `dy@192.168.0.215` 네트워크에서 동작 중이며 제어 대상 PC와 연결되어 있다. 개발 중인 소스코드는 Pi의 `~/windows_control`에 위치하고 Rust 셋업은 완료되어 있으나, 로컬 OCR 검증용 모델은 현재 미설치 상태다(Pi 4B / aarch64 / RAM 4GB급, `/dev/video0` MJPEG 1920×1080, `/dev/hidg0` 8바이트 키보드, `/dev/hidg1` 5바이트 절대좌표 마우스).
  - 원격 기존 저장소의 변경을 덮어쓰지 않으며, 실험 배포는 별도 임시 디렉터리를 사용한다.
- **개발·배포·검증 워크플로 (PC → Git → Pi)**:
  1. **PC 개발 및 1차 테스트 (`MOCK`/`REPLAY`)**: 현재 작업 PC에서 코드를 개발하고 로컬 검증(`cargo fmt --check`, `cargo check --offline`, `cargo test --offline`, `git diff --check`) 및 LangGraph 모의 테스트를 수행한다.
  2. **Git 업로드 (작업 브랜치 기준)**: 커밋·푸시 전 `git status`로 `.secrets/` 등 민감 파일과 임시 로그·이미지가 제외되었는지 확인하고 작업 브랜치에 푸시한다(`master` 직접 푸시 지양, 의존성 변경 시 `Cargo.lock` 포함).
  3. **Pi Git 싱크**: Pi(`dy@192.168.0.215`, `~/windows_control`)에서 기존 로컬 변경 유무를 확인한 뒤 fast-forward 싱크(`git pull --ff-only`)를 수행한다. 미커밋 변경이 있거나 격리 실험이 필요한 경우 기존 저장소를 덮어쓰지 않고 별도 `git worktree` 또는 임시 디렉터리를 사용한다.
  4. **Pi 2차 테스트 (`REAL`)**: PC에서 푸시한 동일 `commit_sha`로 Pi(ARM64)에서 빌드·실행 및 재캡처(recapture) 검증을 수행하고, 증적에 `REAL` 라벨과 `commit_sha`를 기록한다.
  - **컴포넌트별 실행 위치**: 장치 측 Rust 코드는 위 흐름대로 Pi에서 2차 실장비 검증까지 수행하고, LangGraph 외부 AI 에이전트는 설계서의 책임 분리에 따라 현재 PC에서 실행하며 Pi(`192.168.0.215`) 및 LLM(`192.168.0.18:8002`)과 연동한다.
- **코딩·실행 기본 규율**:
  - 기본 실행은 도움말만 표시하고, 실제 HID 입력은 명시적인 CLI/API 명령으로만 수행한다.
  - 지원하지 않는 문자는 입력 전 전체 문자열을 검사하여 오류를 반환한다.
  - 개발 중 생성하는 Python 및 기타 임시·보조 스크립트는 반드시 현재 프로젝트 디렉터리 내부에 작성하고, 용도가 다하면 즉시 삭제한다.
  - 로컬 검증: 작업 전후 `cargo fmt --check`, `cargo check --offline`, `cargo test --offline`, `git diff --check`를 확인한다(향후 CI 게이트 기준 `clippy` 및 의존성·취약점 검사 포함).
  - 실장비 검증 사이클: `소스 수정 → 빌드/실행(cargo run --offline) → 재캡처(recapture) → 새 관측 근거로 상태 재정의`. 프로세스 종료 코드나 입력 전송 완료만으로 성공을 선언하지 않는다.
  - **개발 Step 상태 기록 및 보고 (`STATUS.md`)**: 매 개발 Step을 마칠 때마다 프로젝트 현재 상태·구현/미구현 현황·검증 증적(`MOCK`/`REPLAY`/`REAL`, `commit_sha`, 직접 지시 vs 에이전트 자율 판단 구분)·다음 Step을 [STATUS.md](STATUS.md)에 업데이트한 뒤 사용자에게 보고한다.
- **설계 변경 추적**: 설계를 변경할 때는 요구사항 ID, 영향 모듈, 시험 케이스, 변경 이유를 함께 기록한다.

## 6. 테스트 증적·필수 라벨 및 성능 기준

- **필수 환경 라벨 (확정)**: 모든 테스트 결과물(JSON/JUnit 속성, 로그 헤더, 이미지·영상 파일명 및 sidecar manifest, 보고서 표·행)에 아래 세 라벨 중 하나를 반드시 부착한다.
  - `MOCK`: 가상 HID/Capture, 모의 네트워크 등 (논리·상태 머신·정책 검증)
  - `REPLAY`: 저장된 영상·행동 이력 재생 (인식·검증·회귀 시험. 원본이 `REAL`이어도 재생 시험은 `REPLAY`)
  - `REAL`: 실제 Pi 및 물리 입출력 장비 수행 (대상 OS/HMI, 연결·모듈 등 실환경 정보 기록)
- **증적 규칙**:
  - 파일명 규칙 예: `MOCK_TC-001_run-01.json`, `REPLAY_TC-021_run-02.png`, `REAL_TC-045_run-03.log`.
  - 혼합 실행은 단계별 개별 라벨과 결과를 분리하고 통합 보고서에 출처를 명시한다.
  - `MOCK`/`REPLAY` 결과를 `REAL` 실장비 성능·안전 합격 근거로 대체하지 않으며, 실물 미사용 시험에 가상의 `device_id`를 부여하더라도 `REAL`로 표기하지 않는다. 미수행 항목은 완료로 기재하지 않는다.
- **초기 성능·안전 검증 목표 (`REAL` 측정 대상)**:
  - **HID 지연**: `P95 ≤ 200 ms` (장치 수신 후 첫 HID Report 전달까지; 큐 포함 여부 분리 기록)
  - **Capture**: `FHD 15 FPS` 초기 합격 목표, 최대 `30 FPS` 지원 검증 (캡처 FPS와 분석 FPS 분리)
  - **Snapshot**: `P95 ≤ 500 ms` (장치 내부 생성/인코딩 시간과 외부 RTT 분리)
  - **OCR**: `ROI ≤ 2초`, `전체 화면 ≤ 5초` 초기 목표 (`P95`, ROI 크기, cold/warm, 모델 버전 명시)
  - **안정성·안전**: 24시간 연속 운영, 중복 실행·비인가 행동·잠금 중 일반 HID·재시작 자동 실행 `0건` 목표

## 7. 선행·미확정 기술 검증 항목 (임의 확정 금지)

아래 항목은 실물 시험, 라이선스 확인, 현장 위험 평가 완료 전까지 미확정 사항으로 관리한다.

- **USB Gadget**: Pi 4 USB-C OTG 및 전원 공유/역류/전압 강하 제약, 독립 전원 연결 방식, USB 캡처/모뎀 동시 부하, 입력 해제 실증.
- **LTE/5G**: 모뎀 선정, 국내 통신 호환성·인증, 전력·USB 부하, Failover/Failback 전환 시간.
- **물리 중단 스위치**: OS 멈춤 시에도 입력 차단 가능한지 여부, 스위치 회로 및 Fail-safe 동작 검증.
- **로컬 OCR 모델 선정**: `OCRia-nano-1` 등 경량 후보 모델의 배포 라이선스, ARM64 추론 호환성, 한·영 CER, 박스 위치 정확도, cold/warm 지연, 4GB RAM 복합 부하 비교(특정 모델 선정 보류 상태).
- **운영 수치 임계값**: Queue 크기, Lease 기간, 이미지 보존 기간·용량, 온도·자원 한도, 안전 중단 지연, 정확도 정량 임계값.
- **현장 보안 승인**: 원본 화면 반출 승인, 키 보호 방식, 저장 암호화 키 수명, TLS 및 업데이트 신뢰 체계.

## 8. 외부 AI 에이전트(LangGraph) 및 LLM 연동 규칙

- **역할 및 초기 과제**: 장치 코어(`Sensor + Actuator`)와 분리된 외부 Agent 책임에 따라 **LangGraph 기반 AI 에이전트를 개발하여 초기 워크플로를 구축하고 동작을 확인**한다.
- **AI 모델 조회**: 필요한 AI 모델 목록과 식별자는 `http://192.168.0.18:8002/v1/models`를 조회하여 확인한다.
- **인증 키 사용 및 직접 조회 금지 규칙 (엄수)**:
  - LLM API 인증 키는 `.secrets/llm_api_key`를 사용한다.
  - `.secrets/llm_api_key` 파일의 내용을 직접 조회(파일 읽기 도구 사용, `cat`/`Get-Content` 등 셸 명령으로 출력, 대화·로그·응답에 포함)하지 않는다.
  - 실행 코드나 스크립트가 런타임에 파일 경로 또는 환경변수를 통해 프로그램적으로만 키를 로드하도록 구현하며, 키 값이 로그·콘솔·문서·Git 추적 대상에 노출되지 않도록 한다.

