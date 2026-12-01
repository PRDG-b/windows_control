# windows_control 프로젝트 현황 (`STATUS.md`)

> 최종 갱신: 2026-12-01 | 기준 설계서: [docs/rpi_actuator_design.md](docs/rpi_actuator_design.md) (`RPI-ACT-SDD-001` v1.0) | 작업 브랜치: `feat/initial-actuator-langgraph-workflow`

## 1. 현재 단계 요약

- **현재 단계**: **초기 구축 단계 — Step 1 완료** (`RPI-ACT-SDD-001` v1.0 기반 `/mcp` Streamable HTTP MCP 서버 + 멀티모달 Vision/MCP LangGraph 외부 에이전트 연동 및 `REAL` 완전 자율 E2E PoC 검증 완료 → Step 2 진입 전)
- **기준 커밋**:
  - 장치 측 Rust 실장비 검증 바이너리 (`/mcp` + REST): `69b956b984b6c219a7c1cb264013999d51bf02a5`
  - 외부 LangGraph 에이전트 (`wc-agent`): Step 1 자율 루프 안정화 패치(`agent/src/wc_agent/actuator_client.py`, `agent/src/wc_agent/graph.py`, `agent/tests/test_mcp_workflow_mock.py`) 로컬 `MOCK` 및 Pi `REAL` 검증 완료 (`feat/initial-actuator-langgraph-workflow` 브랜치 커밋)

---

## 2. 구현 및 검증 현황 (`MOCK` / `REPLAY` / `REAL` 분리)

### A. 완료된 항목

1. **장치 측 Rust Sensor + Actuator 코어, HTTP REST & `/mcp` 서버** ([src/actuator.rs](src/actuator.rs), [src/actuator_http.rs](src/actuator_http.rs), [src/actuator_mcp.rs](src/actuator_mcp.rs), [src/main.rs](src/main.rs), [tests/actuator_contract.rs](tests/actuator_contract.rs), [tests/actuator_mcp.rs](tests/actuator_mcp.rs))
   - 외부 크레이트 추가 없이 `--offline` 빌드 유지 (`serve-mock <addr>` / `serve <addr>`, 기본 실행은 도움말만 출력).
   - 10개 REST 엔드포인트(`GET /api/v1/device`, `GET /api/v1/status`, `POST /api/v1/control/lease`, `POST /api/v1/control/stop`, `POST /api/v1/control/resume`, `POST /api/v1/observations`, `POST /api/v1/observations/ocr`, `POST /api/v1/commands`, `GET /api/v1/commands/{id}`, `GET /api/v1/images/{id}`) 및 `POST /mcp`(JSON-RPC 2.0 `2025-03-26`, 15개 MCP 툴: `get_device_info`, `get_device_status`, `get_screen_info`, `capture_screen`, `capture_region`, `recognize_text`, `mouse_move`, `mouse_click`, `keyboard_type`, `keyboard_press`, `wait`, `execute_actions`, `get_execution_status`, `manage_lease`, `stop_execution`; 관리자용 `resume`은 MCP 비노출).
   - ROI `capture_region` crop + `FilterType::Triangle` 리사이즈 + `base64_encode` 인라인 이미지 반환 + ROI→전체 화면 좌표 역변환 OCR, 동일 `ACTUATOR_API_KEY` 보안 경계 공유.
   - 안전 불변조건: `Mutex` 직렬 HID 실행, Lease 소유권/TTL 갱신 및 `screen_generation` 검사, `stop`/`resume` 안전 잠금 및 `release_all`, 미지원 문자·범위 초과 좌표 사전 차단, `command_id` 멱등성/충돌(`409`), 16프레임 Ring Buffer, `execution_status`와 `task_success` 분리.
   - **PC 검증 (`MOCK` / `REPLAY`, `69b956b`)**: `cargo test --offline --no-fail-fast` **69 passed, 0 failed** (`actuator_contract` 8건 + `actuator_mcp` 2건 포함).
   - **Pi ARM64 검증 (`MOCK`, `69b956b`)**: `cargo test --offline --test actuator_mcp --test actuator_contract` **8 + 2 passed, 0 failed** 및 바이너리 빌드 완료.

2. **외부 LangGraph AI 에이전트 — MCP + 멀티모달 Vision (`agent/`)** ([agent/src/wc_agent/](agent/src/wc_agent/), [agent/tests/test_mcp_workflow_mock.py](agent/tests/test_mcp_workflow_mock.py), [agent/tests/test_workflow_mock.py](agent/tests/test_workflow_mock.py))
   - `httpx` 기반 JSON-RPC 2.0 `McpActuatorClient` (`--transport mcp` 기본 / `rest` 하위 호환) 및 동적 `tools/list` 스키마 바인딩, `--vision`/`--no-vision` 멀티모달 `image_url`(JPEG Base64) 입력 구현.
   - `bootstrap → observe → plan → policy_gate → act (자동 Lease renew 포함) → reobserve → finalize` 워크플로, 비절단 `executed_actions_log` 제공 및 LLM(`gpt-oss-120b`, `.secrets/llm_api_key` 런타임 로드) 연동.
   - **PC 검증 (`MOCK`)**: `uv run pytest -v` **10 passed, 0 failed** (`test_mcp_workflow_mock.py` 5건 + `test_workflow_mock.py` 5건).
   - **PC 통합 (`MOCK` + 실 LLM, `serve-mock`, `69b956b`)**: `list-mcp-tools` 15종, observe-only (`task_success=true`, `hid_step_count=0`), `--allow-hid --vision` (`changed_ratio=0.006944`) 통과.

3. **실장비 PoC (`REAL-POC-01` 및 `Step 1 Scenario A`, Pi `192.168.0.215` + Windows 11 대상 PC)**
   - **이전 베이스라인 (`REAL-POC-01`, `3900f2a` + `a909497`)**: 직접 REST 지시로 브라우저 열기 + 에이전트 자율 `RUN` 클릭(`obs-35`→`obs-38`) 및 `/oracle` `clicks=1` 검증.
   - **Step 1 MCP Observe-only (`REAL`, `69b956b`)**: `list-mcp-tools` 15종, Vision 기반 바탕화면 및 열린 `열기` 대화상자 식별(`task_success=true`, `hid_step_count=0`).
   - **Step 1 Scenario A 완전 자율 E2E (`REAL`, 수동 REST HID 지시 `0`건, Pi `69b956b` + 패치된 `wc-agent`)**:
     - **[에이전트 자율 수행 (`wc-agent run --allow-hid --vision --max-steps 12`)]** `step_count=6`, `hid_step_count=5`: ① `mouse_move(960,540)` 절전 해제(`changed_ratio=0.908549`) → ② `keyboard_press(win+r)` 실행창 열기 → ③ `keyboard_press(enter)` Edge로 `http://192.168.0.20:8766/` 열기(`img-72` `READY` 확인) → ④ `recognize_text`(`obs-73`, 86 words) 1회 호출 후 `mouse_click(111, 606)`으로 `RUN` 1회 클릭(`changed_ratio=0.007377`, `img-76` `COMPLETED` 확인) → ⑤ `keyboard_press(ctrl+w)`로 탭/Edge 닫기(`changed_ratio=0.950556`, `img-79` 깨끗한 바탕화면 복원) → ⑥ `finish_task` (`task_success=true`, Lease `2ae587e4-e99a-43c8-90bf-0e886a0c1818` 정상 해제).
     - **독립 오라클 및 이미지 3중 검증**: `http://192.168.0.20:8766/oracle` → `{"phase":"completed","clicks":1,"scenario":"success"}`; Pi `img-72`(`READY`), `img-76`(`COMPLETED`), `img-79`(바탕화면 복원) 실제 이미지 확인.

### B. 현재 한계 및 미구현 항목

- **로컬 경량 AI OCR 모델 미설치**: `ocr_models_installed=[]` 상태(`ocr_mode="none"` 기본, `"tesseract"` 요청형 fallback만 동작; `OCRia-nano-1` 등 모델 비교·선정 보류).
- **MVP 1/2·확장 미구현**: Cargo Workspace 분리 및 `rerun` 코어 분리(Pi 초기 빌드 시간 단축), 한글·조합키·좌표 추상화, SQLite(`sqlx`) 영속 상태·제한 FIFO, API Key 해시/RBAC/TLS, 물리 중단 스위치 연동, 변화 감지/Template/SSE, LTE·5G/Headscale/Failover, CLI/Web UI/Debian 패키지/OS 이미지/Rollback.

---

## 3. 실장비 및 환경 현황

- **작업 PC**: `192.168.0.20` (LangGraph `wc-agent` 실행 및 LAN 테스트 웹 서버 호스팅)
- **Raspberry Pi**: `dy@192.168.0.215` (Pi 4B / aarch64 / RAM 4GB, `/dev/video0` 1920×1080 MJPG, `/dev/hidg0`, `/dev/hidg1`, Rust 1.99.1, `tesseract` + `v4l2-ctl` 설치, 로컬 AI OCR 모델 미설치)
  - 원격 `~/windows_control`의 기존 변경(`M src/visual_dom_live.rs`)은 보존하며, 검증은 격리된 `~/windows_control-worktree-actuator`에서 수행.
- **LLM 서버**: `http://192.168.0.18:8002/v1` (`gpt-oss-120b` `mode: chat`, 인증 키 `.secrets/llm_api_key` 런타임 로드)

---

## 4. 다음 개발 Step 체크리스트

- [x] **Step 1**: 장치 측 `/mcp` Streamable HTTP MCP 서버 및 표준 MCP 툴 노출 + 외부 LangGraph 에이전트 MCP/Vision 클라이언트 연동 (`MOCK` 69 Rust + 10 Python + `REAL` Scenario A 완전 자율 E2E 완료)
- [ ] **Step 2 (다음 개발 Step)**: Cargo Workspace 분리 및 `rerun` 의존성 분리(Pi ARM64 빌드 경량화), 한글/조합키·좌표 추상화(MVP 1 정리)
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
| 2026-12-01 | 초기 구축 4 | 초기 구축 상태 정리([STATUS.md](STATUS.md)) 및 매 Step 상태 갱신·보고 규칙([GEMINI.md](GEMINI.md)) 반영 | `69b956b` | 문서화 |
| 2026-12-01 | Step 1 | `/mcp` Streamable HTTP (15개 MCP 툴) + ROI/리사이즈 + `wc-agent` MCP/Vision 클라이언트 전환, PC `MOCK` (Rust 69 + Python 10 + 실 LLM) 및 Pi `REAL` Scenario A 완전 자율 PoC(`/oracle` `clicks=1`, `completed`) 완료 | `69b956b` (Pi/MCP) + 작업 브랜치 최신 커밋 (`wc-agent`·`STATUS.md`) | `MOCK` / `REAL` |
