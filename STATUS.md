# windows_control 프로젝트 현황 (`STATUS.md`)

> 최종 갱신: 2026-12-01 | 기준 설계서: [docs/rpi_actuator_design.md](docs/rpi_actuator_design.md) (`RPI-ACT-SDD-001` v1.0) | 작업 브랜치: `feat/initial-actuator-langgraph-workflow`

## 1. 현재 단계 요약

- **현재 단계**: **초기 구축 단계** (`RPI-ACT-SDD-001` v1.0 설계 확정 → 초기 Sensor+Actuator HTTP API 및 LangGraph 외부 AI 에이전트 PoC 검증 완료, MVP 1/2 진입 전)
- **기준 커밋**:
  - 장치 측 Rust 실장비 검증 바이너리: `3900f2ac282682cdfb4ef1c6cbd2f58424a8c27c`
  - 외부 LangGraph 에이전트(`wc-agent`) 최신: `a909497f4cfd03fce3935555788a53181b9207ac`

---

## 2. 구현 및 검증 현황 (`MOCK` / `REPLAY` / `REAL` 분리)

### A. 완료된 항목

1. **장치 측 Rust Sensor + Actuator 코어 & HTTP REST API** ([src/actuator.rs](src/actuator.rs), [src/actuator_http.rs](src/actuator_http.rs), [src/main.rs](src/main.rs), [tests/actuator_contract.rs](tests/actuator_contract.rs))
   - 외부 크레이트 추가 없이 `--offline` 빌드 유지 (`serve-mock <addr>` / `serve <addr>`, 기본 실행은 도움말만 출력).
   - 9개 REST 엔드포인트 구현: `GET /api/v1/device`, `GET /api/v1/status`, `POST /api/v1/control/lease`, `POST /api/v1/control/stop`, `POST /api/v1/control/resume`, `POST /api/v1/observations`, `POST /api/v1/commands`, `GET /api/v1/commands/{id}`, `GET /api/v1/images/{id}` (선택적 `ACTUATOR_API_KEY` 인증 포함).
   - 안전 불변조건: `Mutex` 직렬 HID 실행, Lease 소유권 및 `screen_generation` 검사, `stop`/`resume` 안전 잠금 및 `release_all`, 미지원 문자·범위 초과 좌표 사전 차단, `command_id` 멱등성/충돌(`409`), 16프레임 Ring Buffer, `execution_status`와 `task_success` 분리.
   - **PC 검증 (`MOCK` / `REPLAY`, `3900f2a`)**: `cargo test --offline --no-fail-fast` **66 passed, 0 failed** (`actuator_contract` 8건 포함).
   - **Pi ARM64 검증 (`MOCK`, `3900f2a`)**: `cargo test --offline --test actuator_contract` **8 passed, 0 failed** 및 바이너리 빌드 완료.

2. **외부 LangGraph AI 에이전트 (`agent/`)** ([agent/src/wc_agent/](agent/src/wc_agent/), [agent/tests/test_workflow_mock.py](agent/tests/test_workflow_mock.py))
   - `bootstrap → observe → plan → policy_gate → act → reobserve → finalize` LangGraph `StateGraph` 워크플로 구현.
   - LLM 서버(`http://192.168.0.18:8002/v1/models`) 조회 → `gpt-oss-120b` (`mode: chat`) 선택, `.secrets/llm_api_key` 런타임 로드(`SecretStr`, 직접 조회·로그 출력 금지).
   - **PC 검증 (`MOCK`)**: `uv run pytest -v` **5 passed, 0 failed** (`allow_hid=False` 차단, `UNKNOWN` 재시도 금지, `safety_locked` fail-closed, 정상 클릭·재관찰·Lease 해제).
   - **PC 통합 (`MOCK` + 실 LLM, `127.0.0.1:18080`, `3900f2a`)**: observe-only (`task_success=true`, `step_count=0`) 및 `--allow-hid` (`mouse_click(960,540)`, `changed_ratio=0.006944`, `task_success=true`) 통과.

3. **실장비 PoC (`REAL-POC-01`, Pi `192.168.0.215` + Windows 11 대상 PC)**
   - **Observe-only (`REAL`, `3900f2a`)**: `1920x1080`, `capture_status="ready"`, `safety_locked=false`, `ocr_models_installed=[]`, `ocr_status="not_evaluated"`, 재캡처(`obs-2`/`img-2` JPEG 40,464B) 확인.
   - **실물 HID PoC (`REAL`, Rust `3900f2a` + Agent `a909497`)**:
     - **[직접 REST 지시]** 화면 절전 해제(`wake_mouse`), `Win+R`, Edge 모달 닫기(`(1165, 704)`), `Ctrl+L`, 테스트 웹앱(`http://192.168.0.20:8766/`) 이동, `Reset` 클릭, `Ctrl+W` 원복 및 매 단계 재캡처·실제 이미지 확인.
     - **[에이전트 자율 수행 (`wc-agent`, OCR JSON 입력·이미지 미입력)]** `obs-35` Tesseract OCR에서 `RUN@(85,596,53,21)` 중심 `(112, 607)` 산출 → `mouse_click(112, 607)` (`SUCCEEDED`, `changed_ratio=0.002253`) → 재관찰 `obs-38` `COMPLETED` 확인 → `finish_task` (`task_success=true`, `step_count=1`).
     - **독립 오라클 검증**: `http://192.168.0.20:8766/oracle` → `{"phase":"completed","clicks":1,"scenario":"success"}`.

### B. 현재 한계 및 미구현 항목

- **MCP 서버(`/mcp`) 및 MCP 툴 미구현 (0개)**: 현재 에이전트는 LangChain 로컬 함수 툴 3개(`propose_action`, `finish_task`, `abort_task`)로 REST API를 호출함.
- **에이전트 시각 입력 미적용**: 현재 에이전트는 캡처 이미지 바이트를 직접 보지 않고 Tesseract OCR 텍스트·바운딩박스 JSON만 입력받음.
- **로컬 경량 AI OCR 모델 미설치**: `ocr_models_installed=[]` 상태(`ocr_mode="none"` 기본, `"tesseract"` fallback만 동작; `OCRia-nano-1` 등 모델 비교·선정 보류).
- **MVP 1/2·확장 미구현**: Cargo Workspace 분리 및 `rerun` 코어 분리(Pi 초기 빌드 시간 단축), 한글·조합키·좌표 추상화, SQLite(`sqlx`) 영속 상태·제한 FIFO, API Key 해시/RBAC/TLS, 물리 중단 스위치 연동, Ring Buffer 고도화/ROI/변화 감지/Template/SSE, LTE·5G/Headscale/Failover, CLI/Web UI/Debian 패키지/OS 이미지/Rollback.

---

## 3. 실장비 및 환경 현황

- **작업 PC**: `192.168.0.20` (LangGraph `wc-agent` 실행 및 LAN 테스트 웹 서버 호스팅)
- **Raspberry Pi**: `dy@192.168.0.215` (Pi 4B / aarch64 / RAM 4GB, `/dev/video0` 1920×1080 MJPG, `/dev/hidg0`, `/dev/hidg1`, Rust 1.99.1, `tesseract` + `v4l2-ctl` 설치, 로컬 AI OCR 모델 미설치)
  - 원격 `~/windows_control`의 기존 변경(`M src/visual_dom_live.rs`)은 보존하며, 검증은 격리된 `~/windows_control-worktree-actuator`에서 수행.
- **LLM 서버**: `http://192.168.0.18:8002/v1` (`gpt-oss-120b` `mode: chat`, 인증 키 `.secrets/llm_api_key` 런타임 로드)

---

## 4. 다음 개발 Step 체크리스트

- [ ] **Step 1**: 장치 측 `/mcp` Streamable HTTP MCP 서버 및 표준 MCP 툴 노출 + 외부 LangGraph 에이전트 MCP 클라이언트 연동
- [ ] **Step 2**: Cargo Workspace 분리 및 `rerun` 의존성 분리(Pi ARM64 빌드 경량화), 한글/조합키·좌표 추상화(MVP 1 정리)
- [ ] **Step 3**: SQLite 영속 상태, API Key 해시/RBAC/TLS, 제한 FIFO 큐 및 안전 정책 강화(MVP 2)
- [ ] **Step 4**: 로컬 AI OCR 후보 모델 비교·선정, ROI/변화 감지/Template/SSE 확장(확장 1)
- [ ] **Step 5**: 하드웨어 선행 PoC(USB-C OTG/전원, 물리 중단 스위치 Fail-safe, 네트워크 Failover)

---

## 5. Step 진행 이력

| 일자 | Step | 요약 | 기준 `commit_sha` | 환경 라벨 |
|---|---|---|---|---|
| 2026-11-30 | 초기 구축 1 | `RPI-ACT-SDD-001` 기반 `GEMINI.md` 정비 및 PC-Git-Pi 워크플로 확정 | `3900f2a` | `MOCK` / `REPLAY` |
| 2026-11-30 | 초기 구축 2 | Rust Sensor+Actuator HTTP REST API 및 LangGraph `wc-agent` 구현·PC/Pi 계약 테스트·Pi observe-only 확인 | `3900f2a` | `MOCK` / `REAL`(observe-only) |
| 2026-11-30 | 초기 구축 3 | `REAL-POC-01` 실물 HID + 자율 `RUN` 클릭 + 3중 검증(`img-38`, OCR, `/oracle` `clicks=1`) 및 원복 완료 | `3900f2a` (Pi) / `a909497` (Agent) | `REAL` |
| 2026-12-01 | 초기 구축 4 | 초기 구축 상태 정리([STATUS.md](STATUS.md)) 및 매 Step 상태 갱신·보고 규칙([GEMINI.md](GEMINI.md)) 반영 | 미커밋 (작업 중) | 문서화 |
