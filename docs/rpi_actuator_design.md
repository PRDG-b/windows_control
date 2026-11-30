# 독립형 PC/HMI 제어 장치 개발 설계서

문서 ID: RPI-ACT-SDD-001 \| 버전 1.0 \| 2026.11.30

설계 기준: 1~9차 확정 답변 / 개발 및 현장 검증용

## 개발 목적

대상 PC에 별도 소프트웨어를 설치하지 않고 HDMI 영상과 USB HID를 이용하여 외부 시스템에 관찰·행동·검증 기능을 제공한다. 장치는 제한적 자율 실행을 담당하며, 목표 설정과 UI 의미 판단은 외부 에이전트의 책임이다.

## 문서 규범

확정: 사용자 선택에 따른 요구사항. 권장: 구현 상세의 제안으로 검증 후 채택. 검증: 실제 장비 또는 라이선스 확인이 필요한 항목. 본 문서는 구현 및 시험 계획이며 실제 시험 성적서는 아니다.

## 목차

| **장**    | **내용**                                 |
|-----------|------------------------------------------|
| **01–03** | 범위, 하드웨어, 소프트웨어 아키텍처      |
| **04–06** | API·MCP, 실행 엔진, 관찰·OCR             |
| **07–09** | 통신, 안전·보안, 저장소                  |
| **10–12** | 운영·배포, 개발 로드맵, 검증             |
| **13–14** | 테스트 증적 규격, 완료 기준 및 기술 검증 |

# 01 요구사항 및 책임 경계

| **항목**      | **확정 요구사항**                                                |
|---------------|------------------------------------------------------------------|
| **역할**      | Sensor + Actuator, PC/HMI 전용, 1:1 연결                         |
| **자율성**    | 원자적 행동 및 제한된 복합 행동. 순차·조건·제한적 재시도만 지원. |
| **기능 구조** | 고정 기능; 동적 Plugin 및 범용 Workflow DSL 제외                 |
| **호출**      | REST 및 장치 내 MCP. 중앙 서버 없이 독립 동작.                   |
| **오프라인**  | 명시적으로 허용된 복합 행동만 정책 범위 내 완료 후 대기.         |
| **최종 목표** | 실제 현장 운영 장치. 테스트 통과 및 현장 Pilot.                  |

## 책임 분리

외부 Agent: 작업 목표, 행동 계획, UI 의미 해석, 위험 판단, 승인 요청, 최종 작업 성공 판정. 장치: 인증, 권한·Lease, 명령 유효성, HID 실행, 관찰, 제한된 조건 검증, 취소 및 증적 관리.

## 제외 범위

중앙 Device Manager, Orchestrator, GUI Mapping 및 Interaction Graph, 로컬 LLM/VLM 행동 계획, 범용 GPIO/PLC/로봇 제어, 다중 PC 제어, 자체 PCB 및 통신 반도체 개발. 외부 중앙 등록·보고 기능은 선택적 송신 인터페이스에 한정한다.

## 필수 설계 불변조건

일반 HID 입력은 단일 실행 경로에서 직렬화한다. 안전 잠금과 물리 중단은 일반 명령보다 우선한다. 승인된 입력의 성공과 실제 작업 성공은 분리한다. 재시작 시 기존 명령을 자동 재생하지 않는다.

# 02 하드웨어 및 물리 연결

| **항목**       | **확정 / 설계 내용**                                                                 |
|----------------|--------------------------------------------------------------------------------------|
| **보드 및 OS** | Raspberry Pi 4 Model B, RAM 4GB, Raspberry Pi OS Lite 64-bit, High Endurance microSD |
| **영상**       | USB HDMI Capture(UVC/V4L2). 별도 복제 영상 출력 또는 HDMI Splitter/Loop-out 지원.    |
| **입력**       | USB Gadget HID 키보드 및 마우스. 절대좌표 기본, 상대좌표 보조.                       |
| **키보드**     | 한글·영문·특수문자·단축키. IME 및 키보드 배치 상태 확인 필요.                        |
| **통신**       | Ethernet, Wi-Fi, LTE/5G 모듈 지원; 현장별 우선순위.                                  |
| **전원**       | 일반 전원, 소프트웨어 Watchdog. USB Gadget 연결 시 전원 역류 및 전압 강하 검증.      |
| **안전**       | 로컬 중단 및 물리 제어 스위치. 추가 상태 표시 장치 없음.                             |

## 연결 구조

대상 PC HDMI → Splitter(필요 시) → 모니터 + USB Capture → Pi USB Host. Pi USB Gadget → 대상 PC USB Host. Pi → LAN/Wi-Fi/셀룰러 → 호출자. 물리 스위치는 원격 HID 차단을 위한 전용 안전 입력으로 사용한다.

## 검증 항목

Pi 4의 USB-C OTG 및 전원 공유 제약, 독립 전원 연결 방식, USB 캡처/모뎀 동시 부하, EDID·화면 복제·멀티모니터 매핑을 실물 검증한다. 30 FPS는 최대 지원 목표이며 초기 합격 기준은 FHD 15 FPS이다. 스위치가 OS 정지 시에도 입력 차단 가능한지는 별도 검증한다.

# 03 소프트웨어 아키텍처

단일 Rust Runtime 프로세스 + 기능별 Crate. REST/MCP는 동일한 application service를 호출하고 인증 및 정책 검사를 우회할 수 없다. 설치·업데이트·Gadget 초기화는 별도 권한의 OS 서비스로 분리한다.

| **계층**        | **책임 및 권장 기술**                                                          |
|-----------------|--------------------------------------------------------------------------------|
| **Interface**   | Axum REST/SSE, rmcp Streamable HTTP, CLI(clap), 경량 HTML/HTMX 관리 UI         |
| **Core**        | 공통 Schema(serde), Command Dispatcher, Validator, Lease, Safety Gate          |
| **Execution**   | Tokio, 제한 FIFO, Atomic/Composite Executor, Step 상태 머신, 취소 토큰         |
| **Hardware**    | USB Gadget/ConfigFS, 기존 HID 및 ScreenCapture 코드 리팩토링, V4L2             |
| **Observation** | Ring Buffer, image/imageproc, Template Matching, OCR(ort/ONNX 후보), GStreamer |
| **Persistence** | SQLite/sqlx, 파일 기반 이미지·템플릿·모델 저장, tracing                        |
| **Operations**  | 설정 TOML, systemd, NetworkManager/ModemManager, Headscale 클라이언트, Metrics |

## 의존 관계

API → core/application → execution → hardware 및 observation. Storage와 Safety는 공통 서비스로 주입한다. Mock 및 Replay 구현은 테스트용 정적 인터페이스로 교체 가능해야 하며 운영 환경에서 동적 Plugin을 허용하지 않는다.

## Cargo Workspace 권장 구성

actuator-runtime, core, api, mcp, execution, hid, capture, observation, ocr, safety, storage, network, management, metrics, cli. config/, migrations/, tests/{unit,contract,replay,hardware,security,benchmark}, deploy/{debian,systemd,image}, docs/ 및 AGENTS.md를 둔다.

# 04 REST API 및 MCP 계약

| **API (권장 경로)**                   | **기능 / MCP Tool**                                                      |
|---------------------------------------|--------------------------------------------------------------------------|
| **GET /api/v1/device**                | get_device_info, capability 및 버전                                      |
| **GET /api/v1/status**                | get_device_status                                                        |
| **POST /api/v1/observations**         | capture_screen, capture_region, get_screen_info                          |
| **POST /api/v1/observations/ocr**     | recognize_text                                                           |
| **POST /api/v1/commands**             | mouse_move/click/drag/scroll, keyboard_press/type, execute_actions, wait |
| **GET /api/v1/commands/{id}**         | get_execution_status, 동기/비동기 결과                                   |
| **POST /api/v1/commands/{id}/cancel** | cancel_execution                                                         |
| **POST /api/v1/control/lease**        | 획득·갱신·회수(별도 operation 또는 경로)                                 |
| **POST /api/v1/control/stop**         | 전체 중단 및 잠금                                                        |
| **POST /api/v1/control/resume**       | 관리자 승인 및 상태 검사 후 재개                                         |
| **GET /api/v1/images/{id}**           | 권한 및 만료 확인 후 바이너리 반환                                       |
| **GET /api/v1/events**                | SSE 상태·실행·화면 변화 이벤트                                           |

MCP는 /mcp Streamable HTTP로 개별 Tool과 복합 Tool을 제공한다. 관리 기능은 일반 MCP Tool에 노출하지 않는다. API Key 기반 인증을 REST와 MCP에 동일하게 적용한다.

## 응답 규칙 (권장)

동기 요청은 완료 결과, 비동기 요청은 202 및 command_id 반환. 400 Schema 오류, 401 인증 실패, 403 권한/정책 거부, 409 중복 내용 충돌·Lease 충돌, 429 큐/호출 제한, 503 장치 준비 실패를 일관되게 표현한다. 응답에는 error_code, message, retryable, command_id를 포함한다.

# 05 명령 규격 및 실행 엔진

## Command Envelope (권장 필드)

schema_version, device_id, command_id, lease_id, execution_mode(sync/async), expires_at, actions\[\], constraints(timeout_ms, offline_allowed, retry_policy), observation(capture_before/after, expected_observation_id, screen_generation), approval_ref. 각 Step은 step_id, type, parameters, timeout_ms, condition, on_failure를 가진다.

좌표는 coordinate_type(pixel/normalized/relative)을 명시한다. 픽셀은 원본 프레임 기준이며 정규화는 0~1 범위를 권장한다. 축소 이미지 및 ROI 좌표는 원본으로 환산한다. 화면 세대가 변경되면 이전 명령을 무효화한다.

## 실행 처리

수신 → 인증·Schema 검사 → 중복 확인 → 영속 기록 → 제한 FIFO → 실행 직전 Lease·화면·정책 재검사 → Step 실행 → 조건 검증 → 최종 저장 및 이벤트. 관찰은 병렬 수행하되 행동은 단일 경로에서 직렬 실행한다. 긴급 중단은 큐를 우회한다.

| **상태/정책** | **설계**                                                                                          |
|---------------|---------------------------------------------------------------------------------------------------|
| **명령 상태** | RECEIVED, VALIDATING, QUEUED, RUNNING, SUCCEEDED, FAILED, CANCELLED, TIMED_OUT, UNKNOWN, REJECTED |
| **Step**      | PENDING, RUNNING, SUCCEEDED, FAILED, SKIPPED, CANCELLED, UNKNOWN                                  |
| **재시도**    | 실패 유형 및 행동 특성에 따라 결정. 실행 여부 불명인 비멱등 HID는 재실행 금지.                    |
| **부분 실패** | 중단 기본. 명시적 Step 정책으로만 재시도/건너뛰기.                                                |
| **시간 제한** | 명령·Step·기능별 제한 및 만료 확인. 고정 Delay + 조건 충족 대기.                                  |
| **재시작**    | 기존 명령 자동 실행 금지. 입력 해제 시도, 불확실 상태 기록, 외부 재관찰.                          |

같은 ID와 동일 내용은 기존 상태 반환, 다른 내용은 충돌 처리. 물리 HID와 DB 기록은 원자적 트랜잭션이 아니므로 exactly-once를 주장하지 않는다.

# 06 관찰·검증 및 로컬 OCR

| **항목**      | **확정 설계**                                                                         |
|---------------|---------------------------------------------------------------------------------------|
| **프레임**    | 저속 상시 수집 + 요청 시 고속 수집, 제한 Ring Buffer, 최신 프레임의 시간·ID·세대 관리 |
| **이미지**    | 원본/축소/고해상도 ROI, 픽셀·정규화 좌표, Resize/Crop/JPEG/PNG                        |
| **변화 감지** | 픽셀 차이 + 영역별 변화율, 장치 기본 무시 영역 + 호출자 Override                      |
| **안정화**    | 연속 변화율 + ROI + Template 조건; 최대 대기시간 적용                                 |
| **Template**  | 전체/ROI 탐색, 점수 및 위치, 직접 전달 또는 등록 ID                                   |
| **OCR**       | 요청형 경량 AI OCR. 전체 화면 또는 ROI. OCRia-nano-1 및 동급 모델 비교.               |
| **증적**      | 명령 전후 + 지정 Step 전후. 요청 이미지 및 중요 증적 선별 저장.                       |
| **장애**      | 자동 재연결, 일반 HID 차단, 화면 세대 증가, 기존 좌표 명령 무효화.                    |
| **이벤트**    | 화면 변화 및 안정화 SSE 이벤트; 요청형 영상 스트리밍.                                 |

## OCR 구현 및 평가

독립 모델 패키지와 manifest를 사용하고 첫 요청 시 CPU 모델을 적재한 뒤 유지한다. 후보는 OCRia-nano-1(https://huggingface.co/llamaindex/OCRia-nano-1)과 경량 OCR 모델이다. ARM64 지원, 한국어·영어 CER, 박스 위치, 메모리, cold/warm 지연, 배포 라이선스를 비교한다. 특정 모델 선정은 보류한다. 추론 동시성 제한 및 OCR 장애 시 명확한 실패 응답을 제공한다.

## 결과 계약

observation_id, frame_id, screen_generation, captured_at, 원본/출력 크기, ROI, image_id, capture_status, changed_ratio, stable을 제공한다. verification_status는 passed/failed/unknown/not_evaluated 및 측정값·근거를 포함한다. execution_status와 task_success를 분리하며 task_success는 외부 Agent 판단으로 남긴다.

# 07 네트워크 및 통신 장애

| **항목**      | **확정 설계**                                                           |
|---------------|-------------------------------------------------------------------------|
| **연결**      | Ethernet/Wi-Fi/LTE·5G, 현장별 우선순위, 자동 Failover 및 Failback       |
| **접근**      | 직접 LAN 접근 + 자체 관리 Overlay Network(Headscale 등), HTTPS/TLS 기본 |
| **식별**      | 고유 Device ID와 고정 Hostname; IP와 분리                               |
| **프로토콜**  | REST + SSE, MCP Streamable HTTP, 이미지 직접 반환 또는 다운로드 API     |
| **전송 품질** | 호출자가 해상도·압축·ROI 지정; 장치 한도 내 처리                        |
| **중앙 연계** | 선택적 Heartbeat, Metrics 및 로그 전송, 중앙 서버 개발 제외             |
| **재연결**    | 미확인 command_id 상태와 장치 상태 조회; SSE 재연결 후 상태 재조회      |

## 연결 상태 머신

CONNECTED → FAILOVER → RECONNECTING → SYNC → CONNECTED. 대체 경로가 없으면 OFFLINE. 우선 경로 복구 시 안정화 시간 및 전환 정책을 거쳐 Failback한다. 활성 네트워크와 호출자 연결 상태는 별개로 관리한다.

## 오프라인 실행

승인된 복합 행동에 offline_allowed, 유효기간, 남은 Step 한도, 위험 제한을 모두 적용한다. 신규 행동은 수신하지 못하며 종료 후 대기한다. 안전 잠금, 물리 스위치, 관리자 회수 및 화면 유실은 오프라인 승인보다 우선한다. Lease 만료 이후 허용 여부는 별도 승인 유효기간으로 명확히 제한하며 기본값은 중단이다.

LTE CGNAT 환경은 공개 인바운드 포트가 아닌 VPN 아웃바운드 연결을 활용한다. 외부 통신 및 원본 화면 반출은 현장 보안 승인 전제로 한다.

# 08 안전 및 보안

| **항목**        | **확정 설계 및 구현 원칙**                                                             |
|-----------------|----------------------------------------------------------------------------------------|
| **인증/암호화** | API Key, HTTPS/TLS + VPN. 키 발급·만료·회수·교체. 검증용 해시 보관 권장.               |
| **권한**        | RBAC + 기능별 세부 권한. Observer/Operator/Safety Operator/Admin 분리 권장.            |
| **Lease**       | 갱신 + 관리자 강제 회수, 타 호출자는 허가된 읽기 전용. 실행 직전 소유권 재확인.        |
| **행동 제한**   | 현장별 Allowlist/Denylist, 단축키/횟수/길이 제한, 화면 프로파일과 상태 기반 금지 영역. |
| **위험 승인**   | 신뢰된 승인 주체의 승인 정보 확인. command 내용·장치·만료에 결합하고 재사용 방지 권장. |
| **화면 유실**   | 모든 일반 HID 차단. 입력 해제 등 안전 기능만 허용.                                     |
| **중단**        | 로컬 및 물리 스위치, 독립 안전 경로, 대기/실행 취소 및 입력 해제, 잠금 영속화.         |
| **재개**        | 관리자 승인 + 장치 상태 검사. 물리 스위치 활성 시 재개 금지.                           |
| **민감 화면**   | 호출 권한 기반 보호(마스킹 미포함). 이미지 접근 권한 및 만료형 다운로드.               |
| **저장 보호**   | 민감 설정·중요 증적 암호화, 구조화 감사 로그 + 선택적 중앙 전송.                       |
| **자원/OS**     | 기능별 Rate Limit + 자원 기반 제한, 전용 사용자 및 systemd Sandboxing.                 |

권장: 모든 Step의 실제 실행 직전 정책을 다시 평가하고, 위험 승인 실패·화면 상태 불확실·자원 장애는 fail-closed로 처리한다. OCR/Template의 오탐 또는 미탐을 안전 보증으로 간주하지 않는다. API Key·민감 입력·원본 이미지 내용은 일반 로그에서 제외한다.

장치의 중단은 산업 설비의 인증된 비상 정지나 PLC 안전 인터록을 대체하지 않는다. 현장 작업자의 입력 자체는 화면만으로 확실히 식별할 수 없으므로 작업자와 제어권 운용 절차를 합의한다.

# 09 영속 상태 및 저장소

| **논리 테이블(권장)**       | **핵심 데이터**                                                                                        |
|-----------------------------|--------------------------------------------------------------------------------------------------------|
| **commands**                | command_id PK, caller_id, request_hash, status, lease_id, created/started/ended_at, result, error_code |
| **command_steps**           | command_id + step_id, status, attempts, timestamps, observation references, verification result        |
| **observations**            | observation_id, frame_id, generation, dimensions, capture timestamp, image reference                   |
| **images / templates**      | id, path, hash, format, size, owner, retention class, created_at, expiry                               |
| **leases / control_state**  | 소유자, 만료, 회수 이력, 잠금 상태 및 원인                                                             |
| **credentials / roles**     | 키 식별자, 검증 해시, 만료, 회수, 권한 매핑                                                            |
| **audit / config_versions** | 행위자, 정책 결정, 버전, 변경 이력, 이전 버전 참조                                                     |

## 저장 및 복구 원칙

SQLite 트랜잭션으로 명령 수락 및 상태 갱신을 관리한다. 이미지 파일은 임시 경로에 기록 후 원자적 이동 및 메타데이터 연결을 권장한다. 시작 시 고아 파일과 누락 참조를 점검한다. DB/파일 오류 발생 시 실행 기록을 확보할 수 없는 신규 행동은 차단한다.

보존 정책은 기간·최대 용량·중요도별로 차등 적용한다. 만료 이미지 참조는 명시적 오류로 반환한다. 로그 순환 및 디스크 여유 공간 임계값을 적용하고 감사 로그 접근은 별도 권한으로 제한한다.

## 백업 범위

확정: 설정 파일 수동 백업만 제공. DB·이미지 자동 백업 및 중앙 백업은 제외한다. 저장 장치 파손 시 실행 기록 및 증적 복구가 보장되지 않는다. 업데이트 트랜잭션을 위한 일시적 복구 사본은 운영 백업과 구분한다.

# 10 설치·운영·배포

| **항목**      | **확정 설계**                                                                        |
|---------------|--------------------------------------------------------------------------------------|
| **초기 설치** | 전용 OS 이미지 + 초기 설정 스크립트. 최초 부팅 시 고유 ID 생성, 선택적 중앙 등록.    |
| **관리**      | CLI + 관리 REST + 경량 Web UI. 상태, 설정, Lease, 진단, 모델, 업데이트 및 안전 잠금. |
| **설정**      | 기본값 \< 현장 프로파일 \< 장치 Override. 검증·버전 관리 및 안전한 Hot Reload.       |
| **배포**      | ARM64 Debian 패키지, 관리자 요청형 원격 업데이트.                                    |
| **Rollback**  | 이전 바이너리 보존 + Health Check 실패 시 자동 복구. DB/설정 호환성 포함.            |
| **모델**      | 독립 모델 패키지 및 로컬 Manifest, 최초 요청 적재 후 유지.                           |
| **진단**      | 시스템·HID·Capture·네트워크·OCR 전체 진단 및 자동 보고서.                            |
| **운영**      | REST + Metrics + 선택적 중앙 Push. 로컬 구조화 로그 및 선택적 중앙 전송.             |
| **유지보수**  | 일반 행동 차단 + 관리자 전용 제한 진단 제어. 안전 잠금 우회 금지.                    |

## 파일 및 서비스 (권장)

/opt/rpi-actuator: 버전별 실행 파일 및 모델. /etc/rpi-actuator: 설정·프로파일·인증 정보. /var/lib/rpi-actuator: DB·이미지·템플릿. /var/log/rpi-actuator: 운영·감사 로그.

systemd: actuator-runtime, gadget-init, update, cleanup timer, NetworkManager, ModemManager, tailscaled. Runtime Watchdog와 OS 권한 분리 적용.

## 업데이트 절차

관리자 요청 → 서명·해시·호환성 검증 → 유지보수 잠금 및 실행 종료 → 버전 설치 → 서비스 시작·자체 진단 → 성공 시 확정 / 실패 시 이전 버전 복구. 복구 후에도 이전 명령 자동 실행 금지.

# 11 개발 로드맵 및 릴리스

| **단계**        | **개발 범위 및 종료 조건**                                                                                         |
|-----------------|--------------------------------------------------------------------------------------------------------------------|
| **MVP 1**       | 기존 Rust HID/Capture 리팩토링, Gadget, 좌표·한글 입력, 물리 중단, Mock 기반 단위 테스트. 안전한 기본 입출력 확인. |
| **MVP 2**       | REST/MCP, 공통 Schema, Queue/Lease, SQLite, 상태 머신, API Key, TLS, 기본 안전 정책·증적. 실제 Agent 호출 확인.    |
| **확장 1**      | Ring Buffer, ROI, 변화 감지, Template, OCR 비교, SSE, 요청형 스트리밍. 관찰–행동–검증 연결.                        |
| **확장 2**      | LTE/5G, Headscale, Failover/Failback, 상세 안전 정책 및 장애 복구. 복합 부하에서 안전 기능 유지.                   |
| **현장 운영 1** | CLI/Web UI, 설정 관리, 모델 관리, 업데이트·Rollback, 진단, Metrics, Debian 패키지 및 OS 이미지.                    |
| **현장 운영 2** | 24시간 안정성, HIL, 장애·보안·물리 중단 시험, 실제 PC/HMI Pilot 및 운영 문서.                                      |

## CI/CD 권장 흐름

GitLab CI: fmt/clippy → 단위·Contract·Replay 테스트 → ARM64 빌드 및 의존성/취약점 검사 → 패키지·모델 manifest 검증 → 실제 Pi HIL(격리된 시험 대상) → 결과 라벨 검증 → 서명 및 릴리스. 실패 시 안정 채널 승격을 차단한다.

Semantic Versioning 및 개발/검증/안정 채널 운영. 소스 commit, Runtime/API/DB/모델 버전, 패키지 checksum을 릴리스에 기록한다. 기존 코드의 실제 품질 및 라이브러리 버전은 착수 시 확인한다.

# 12 검증 계획 및 성능 기준

| **시험 항목** | **합격 기준 / 측정 정의**                                                                                       |
|---------------|-----------------------------------------------------------------------------------------------------------------|
| **HID**       | P95 ≤ 200 ms. 장치 수신 후 첫 HID Report 전달까지; 큐 포함 여부를 분리 기록하고 무부하 기준 별도 측정.          |
| **Capture**   | FHD 15 FPS 초기 합격 목표, 최대 30 FPS 지원 검증. 실제 캡처 FPS와 분석 FPS 분리.                                |
| **Snapshot**  | P95 ≤ 500 ms. 장치 내부 생성/인코딩 시간과 외부 RTT 분리.                                                       |
| **OCR**       | ROI ≤ 2초, 전체 화면 ≤ 5초 초기 목표. P95 적용을 권장하며 ROI 크기·cold/warm·모델 버전 명시.                    |
| **정확도**    | 라벨 Dataset + 실제 행동 시나리오. CER, 위치 오차, 변화 감지 오탐/미탐. 정량 임계값은 기준 데이터 확보 후 확정. |
| **안정성**    | 24시간 연속 운영. 메모리·온도·디스크·오류·처리 지연 추적.                                                       |
| **자원**      | 기능별 한도 + OCR/영상/HID 복합 부하 스트레스. 안전 경로 응답 측정.                                             |
| **장애**      | Runtime 종료, HDMI/HID 분리, 네트워크 전환, 전원 차단, 저장소 부족.                                             |
| **안전**      | 자동 정책 + 실제 물리 중단. 중복 실행·비인가 행동·잠금 중 일반 HID·재시작 자동 실행 0건 목표.                   |
| **보안**      | 인증, 권한, TLS, 입력 검증, Rate Limit, 의존성 및 취약점 점검.                                                  |

Windows, Linux 및 승인된 산업 HMI에서 실물 테스트한다. 지연 분포는 표본 수, 측정 구간, 부하, 장비 사양을 기록하고 MOCK/REPLAY 결과를 실장비 성능 합격 근거로 대체하지 않는다.

# 13 테스트 증적 및 필수 라벨 규격

확정 요구사항: 모든 테스트 결과물에 MOCK, REPLAY, REAL 중 해당 실행 환경 라벨을 반드시 부착한다. 혼합 실행은 단계별 개별 라벨과 결과를 분리하고 통합 보고서에 출처를 명시한다.

| **라벨**   | **정의 및 사용 범위**                                                                         |
|------------|-----------------------------------------------------------------------------------------------|
| **MOCK**   | 가상 HID/Capture, 모의 네트워크 등. 논리·상태 머신·정책 검증에 사용.                          |
| **REPLAY** | 저장된 영상·행동 이력 재생. 인식·검증·회귀 결과에 사용. 원본이 REAL이어도 재생 시험은 REPLAY. |
| **REAL**   | 실제 Pi 및 해당 물리 입출력 장비에서 수행. 대상 OS/HMI, 연결·모듈 등 실환경 정보 기록.        |

## 결과물 계약 (권장 필드)

test_id, run_id, environment_label, case_id, commit_sha, runtime_version, model_version, device_id, hardware_profile, target_os, started_at, ended_at, expected, actual, result(PASS/FAIL/SKIP/ERROR), metrics, artifact_refs, input_dataset_id, source_run_id. 실물 미사용 시험에 가상의 device_id를 부여하더라도 REAL로 표기하지 않는다.

## 파일 및 보고서 규칙

예: MOCK_TC-001_run-01.json, REPLAY_TC-021_run-02.png, REAL_TC-045_run-03.log. JSON/JUnit 속성, 로그 헤더, 이미지·영상의 파일명과 sidecar manifest, 표 및 보고서 행에 동일한 라벨을 기록한다. 원본 이미지 변경을 피하기 위해 파일명과 sidecar를 기본으로 사용하고 보고서 표시본에는 라벨을 표기한다.

CI에서 라벨 누락·유효하지 않은 값·manifest 불일치 시 결과 수집 및 릴리스 승격을 실패 처리한다. 시험 종류별 집계와 원본 증적 링크를 유지한다. 실물 시험의 비인가 제어 0건 등은 해당 수행된 시험 범위에서만 주장한다.

# 14 완료 기준 및 잔여 기술 검증

## 최종 인수 산출물

소스 코드 및 Cargo Workspace, 개발 설계서, OpenAPI 및 MCP Tool 명세, 설정/오류 코드 문서, 설치·운영·장애 대응 매뉴얼, 서명된 Debian 패키지, 전용 OS 이미지, 모델 manifest, 테스트 보고서 및 라벨 부착 증적, 릴리스 기록.

## 인수 게이트

기능 요구사항 구현 및 Contract 검증 완료, REAL 기반 성능·안전 기준 통과, 24시간 연속 운영 완료, 장애 주입 및 보안 테스트 통과, 관리자 업데이트/복구 실증, Windows/Linux 및 승인된 HMI Pilot 완료. 중대한 결함이 남은 릴리스는 안정 채널로 승격하지 않는다.

| **검증 항목**  | **미확정 사항 / 조치**                                                                                               |
|----------------|----------------------------------------------------------------------------------------------------------------------|
| **USB Gadget** | Pi 4 전원·OTG·USB Host 동시 연결 구성 및 입력 해제 실증.                                                             |
| **LTE/5G**     | 모뎀 선택, 국내 통신 호환성·인증, 전력·USB 부하, 전환 시간.                                                          |
| **물리 중단**  | OS 멈춤 시 차단 가능성, 스위치 회로 및 Fail-safe 동작. 안전 인터록 대체 금지.                                        |
| **OCR**        | 후보 모델 라이선스, ARM64 추론 호환성, 정확도·지연 및 4GB 복합 부하.                                                 |
| **운영 기준**  | Queue 크기, Lease 기간, 이미지 보존, 온도·자원 한도, 안전 중단 지연, 정확도 임계값은 측정 및 현장 위험 평가 후 확정. |
| **보안**       | 원본 화면 반출 승인, 키 보호 방식, 저장 암호화 키 수명, TLS 및 업데이트 신뢰 체계.                                   |

설계 변경 시 요구사항 ID, 영향 모듈, 시험 케이스 및 변경 이유를 함께 기록한다. 실제 개발 착수 전 하드웨어 PoC와 안전 검증 계획을 우선 수행한다.
