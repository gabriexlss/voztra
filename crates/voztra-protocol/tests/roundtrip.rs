use voztra_protocol::{
    ApiProtocol, ApiUsageRecord, AudioFile, BASE_PROMPT, BenchmarkResult, ConfirmationRequest,
    Device, DeviceKind, EngineProfile, EngineProvider, EngineState, EngineTest, GpuMetrics,
    InstructionMode, Job, JobStatus, Metrics, ModelEntry, ModelId, ModelQuantization, ModelState,
    Observation, Options, PostProcessMode, QuantizationStatus, RemoteModel, Segment, SegmentTiming,
    Snapshot, TranscriptionRequest, UpdateCommand, UpdateMode, UpdateState, UpdateStatus,
    WordTimestamp, WorkerCommand, WorkerEvent, WorkerMode, newer_version,
};

fn roundtrip<T>(value: &T) -> T
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let json = serde_json::to_string(value).expect("serialize");
    let decoded: T = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(value, &decoded);
    decoded
}

#[test]
fn quantization_ordering_and_metadata() {
    assert_eq!(
        ModelQuantization::ALL,
        [
            ModelQuantization::Q4_0,
            ModelQuantization::Q5_0,
            ModelQuantization::Q5_1,
            ModelQuantization::Q8_0,
            ModelQuantization::F16,
        ]
    );
    for pair in ModelQuantization::ALL.windows(2) {
        assert!(pair[0] < pair[1], "{:?} must be < {:?}", pair[0], pair[1]);
        assert!(pair[0].weight_rank() < pair[1].weight_rank());
        assert!(pair[0].size_multiplier() < pair[1].size_multiplier());
    }
    for (idx, q) in ModelQuantization::ALL.into_iter().enumerate() {
        assert_eq!(q.weight_rank(), idx as u8);
        assert_eq!(ModelQuantization::from_rank(idx as u8), Some(q));
        assert!(q.label_key().starts_with("model.quant."));
        assert!(q.description_key().starts_with("model.quant."));
        roundtrip(&q);
    }
    assert_eq!(ModelQuantization::from_rank(5), None);
}

#[test]
fn model_id_builtin_and_custom() {
    for id in ModelId::BUILTIN {
        let json = serde_json::to_string(&id).unwrap();
        let parsed: ModelId = serde_json::from_str(&json).unwrap();
        assert_eq!(id, parsed);
        assert!(!id.is_custom());
    }
    let turbo_alias: ModelId = serde_json::from_str("\"large-v3-turbo\"").unwrap();
    assert_eq!(turbo_alias, ModelId::Turbo);

    let custom = ModelId::Custom("ggml-pt-custom.bin".to_string());
    assert!(custom.is_custom());
    assert_eq!(
        serde_json::to_string(&custom).unwrap(),
        "\"ggml-pt-custom.bin\""
    );
    roundtrip(&custom);
}

#[test]
fn post_process_mode_roundtrip() {
    for mode in [
        PostProcessMode::Summary,
        PostProcessMode::MeetingMinutes,
        PostProcessMode::GrammarPolish,
        PostProcessMode::Custom("action-items".to_string()),
    ] {
        roundtrip(&mode);
    }
    let legacy: PostProcessMode = serde_json::from_str("\"meeting_minutes\"").unwrap();
    assert_eq!(legacy, PostProcessMode::MeetingMinutes);
}

#[test]
fn api_protocols_and_engine_profile_roundtrip() {
    assert_eq!(ApiProtocol::ALL.len(), 6);
    assert!(ApiProtocol::OpenaiLive.is_live());
    assert!(ApiProtocol::GeminiLive.is_live());
    assert!(!ApiProtocol::OpenaiTranscription.is_live());
    assert!(!ApiProtocol::OpenaiChat.is_live());
    assert!(!ApiProtocol::GeminiContent.is_live());
    assert!(!ApiProtocol::GeminiInteractions.is_live());
    for protocol in ApiProtocol::ALL {
        roundtrip(&protocol);
    }

    let mut profile = EngineProfile {
        id: "eng-1".into(),
        name: "Gemini".into(),
        provider: EngineProvider::Gemini,
        base_url: "https://generativelanguage.googleapis.com".into(),
        live_url: "wss://generativelanguage.googleapis.com/ws".into(),
        protocol: ApiProtocol::GeminiInteractions,
        model: "gemini-3.5-transcribe".into(),
        instructions: "Preserve punctuation.".into(),
        base_prompt: BASE_PROMPT.into(),
        advanced: serde_json::Map::new(),
        temperature: Some(0.0),
        chunk_seconds: 30,
        instruction_mode: Some(InstructionMode::System),
        revision: Some("rev-1".into()),
        temporary: Some(false),
        has_key: Some(true),
    };
    profile
        .advanced
        .insert("max_output_tokens".into(), serde_json::json!(4096));
    roundtrip(&profile);

    let state = EngineState {
        active_id: "eng-1".into(),
        profiles: vec![profile],
        secure_storage: true,
    };
    roundtrip(&state);

    let model = RemoteModel {
        id: "whisper-1".into(),
        name: "Whisper 1".into(),
        description: Some("OpenAI transcription".into()),
    };
    roundtrip(&model);

    let test = EngineTest {
        text: "Olá mundo".into(),
        elapsed: 1.25,
        model: "gemini-3.5-transcribe".into(),
        usage: Some(ApiUsageRecord {
            input_tokens: Some(120),
            output_tokens: Some(18),
            total_tokens: Some(138),
            audio_seconds: Some(4.5),
            estimated_cost_usd: Some(0.0004),
            model: Some("gemini-3.5-transcribe".into()),
            provider: Some("gemini".into()),
            raw: None,
        }),
    };
    roundtrip(&test);
}

#[test]
fn segment_defaults_words_for_v1_5_compat() {
    let legacy = r#"{"start":0.0,"end":2.5,"text":"Olá","timing":"approximate"}"#;
    let seg: Segment = serde_json::from_str(legacy).unwrap();
    assert_eq!(seg.timing, Some(SegmentTiming::Approximate));
    assert!(seg.words.is_empty());

    let with_words = Segment {
        timing: Some(SegmentTiming::Provider),
        start: 0.0,
        end: 1.2,
        text: "Bom dia".into(),
        words: vec![
            WordTimestamp {
                word: "Bom".into(),
                start: 0.0,
                end: 0.5,
                probability: Some(0.98),
            },
            WordTimestamp {
                word: "dia".into(),
                start: 0.5,
                end: 1.2,
                probability: None,
            },
        ],
    };
    roundtrip(&with_words);
}

#[test]
fn snapshot_and_domain_types_roundtrip() {
    let options = Options::default();
    roundtrip(&options);

    let device = Device {
        id: "vulkan:0".into(),
        name: "AMD Radeon RX 7800 XT".into(),
        compute_types: vec!["q4_0".into(), "q5_1".into(), "q8_0".into(), "f16".into()],
        kind: DeviceKind::Gpu,
        backend: Some("vulkan".into()),
        vram_total: Some(16 * 1024 * 1024 * 1024),
        vram_free: Some(14 * 1024 * 1024 * 1024),
    };
    roundtrip(&device);

    let metrics = Metrics {
        cpu: 35.0,
        app_cpu: 12.5,
        ram: 8_000_000_000,
        total_ram: 32_000_000_000,
        app_ram: 512_000_000,
        core_ram: 64_000_000,
        memory_kind: "rss".into(),
        gpus: vec![GpuMetrics {
            index: 0,
            name: Some("RX 7800 XT".into()),
            usage: 42.0,
            used: 2_000_000_000,
            total: 16_000_000_000,
            app_used: Some(1_200_000_000),
            app_usage: Some(38.0),
        }],
    };
    roundtrip(&metrics);

    let job = Job {
        id: "job-1".into(),
        request_id: Some("req-1".into()),
        display_name: Some("Reunião.wav".into()),
        engine: None,
        usage: None,
        microphone: false,
        file: AudioFile {
            id: "file-1".into(),
            name: "Reunião.wav".into(),
            path: "/tmp/reuniao.wav".into(),
        },
        options: options.clone(),
        segments: vec![],
        status: JobStatus::Complete,
        created_at: "2026-12-18T20:00:00Z".into(),
        message: None,
        post_process_mode: Some(PostProcessMode::MeetingMinutes),
        post_processed_text: Some("- Ponto 1".into()),
    };
    roundtrip(&job);

    let model_entry = ModelEntry {
        name: "large-v3".into(),
        id: ModelId::LargeV3,
        bytes: 3_095_033_483,
        installed: true,
        partial: false,
        download_bytes: 3_095_033_483,
        estimated: false,
        custom: false,
        quantizations: vec![QuantizationStatus {
            quantization: ModelQuantization::Q8_0,
            installed: true,
            partial: false,
            bytes: 1_660_000_000,
            download_bytes: 1_660_000_000,
            path: Some("/models/ggml-large-v3-q8_0.bin".into()),
        }],
        error: None,
    };
    roundtrip(&model_entry);

    let observation = Observation {
        model: ModelId::Small,
        device: "cpu".into(),
        compute_type: "q8_0".into(),
        peak_ram: 900_000_000,
        last_ram: 850_000_000,
        date: "2026-12-18T20:00:00Z".into(),
        benchmark: Some(BenchmarkResult {
            duration: 13.7,
            elapsed: 2.1,
            speed: 6.52,
            peak_ram: 900_000_000,
            options,
        }),
    };
    roundtrip(&observation);

    let snapshot = Snapshot {
        engines: None,
        requests: vec![TranscriptionRequest {
            id: "req-1".into(),
            title: "Reunião".into(),
            created_at: "2026-12-18T20:00:00Z".into(),
            job_ids: vec!["job-1".into()],
        }],
        active_job_id: None,
        model_state: ModelState::Loaded,
        loaded: Some(Options::default()),
        operation: None,
        operation_id: None,
        operation_model: None,
        models: vec![model_entry],
        observations: vec![observation],
        cpu_name: "AMD Ryzen 7 7800X3D".into(),
        total_ram: 32_000_000_000,
        ready: true,
        devices: vec![device],
        threads: 8,
        jobs: vec![job],
        error: None,
    };
    roundtrip(&snapshot);
}

#[test]
fn updates_and_confirmation_roundtrip() {
    let state = UpdateState {
        version: "2.0.0".into(),
        mode: UpdateMode::Portable,
        data_path: "/home/user/.local/share/voztra".into(),
        automatic: false,
        status: UpdateStatus::Available,
        available_version: Some("2.1.0".into()),
        percent: Some(50.0),
        message: None,
        checked_at: Some("2026-12-18T20:00:00Z".into()),
    };
    roundtrip(&state);
    roundtrip(&UpdateCommand::Download);
    roundtrip(&ConfirmationRequest {
        id: "c-1".into(),
        title: "Delete model".into(),
        description: "Remove local weights?".into(),
        action: "delete".into(),
    });

    assert!(newer_version("2.0.1", "2.0.0"));
    assert!(newer_version("2.1.0", "2.0.9"));
    assert!(!newer_version("2.0.0", "2.0.0"));
    assert!(!newer_version("1.9.9", "2.0.0"));
    assert!(!newer_version("2.1.0-rc1", "2.0.0"));
    assert!(!newer_version("v2.1.0", "2.0.0"));
}

#[test]
fn worker_commands_and_events_roundtrip_with_helpers() {
    roundtrip(&WorkerMode::Whisper);
    roundtrip(&WorkerMode::Api);

    let cmd = WorkerCommand::Start {
        request_id: Some("r-42".into()),
        generation: Some(7),
        job_id: "j-1".into(),
        audio_path: Some("/tmp/a.wav".into()),
        options: Some(Options::default()),
        profile: None,
        api_key: None,
        microphone: false,
    };
    assert_eq!(cmd.request_id(), Some("r-42"));
    assert_eq!(cmd.generation(), Some(7));
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"type\":\"start\""));
    roundtrip(&cmd);

    let dl = WorkerCommand::Download {
        request_id: Some("r-99".into()),
        generation: Some(3),
        model: ModelId::Turbo,
        quantization: Some(ModelQuantization::Q5_1),
    };
    assert_eq!(dl.request_id(), Some("r-99"));
    assert_eq!(dl.generation(), Some(3));
    roundtrip(&dl);

    let api_cmd = WorkerCommand::ApiTest {
        request_id: Some("r-7".into()),
        generation: Some(2),
        profile: EngineProfile::default(),
        api_key: Some("secret".into()),
    };
    assert!(
        serde_json::to_string(&api_cmd)
            .unwrap()
            .contains("\"type\":\"api-test\"")
    );
    roundtrip(&api_cmd);

    let event = WorkerEvent::Progress {
        request_id: Some("r-42".into()),
        generation: Some(7),
        job_id: "j-1".into(),
        percent: Some(64.5),
        processed: Some(12.9),
        duration: Some(20.0),
        elapsed: Some(3.0),
        speed: Some(4.3),
        eta: Some(1.6),
    };
    assert_eq!(event.request_id(), Some("r-42"));
    assert_eq!(event.generation(), Some(7));
    assert!(
        serde_json::to_string(&event)
            .unwrap()
            .contains("\"type\":\"progress\"")
    );
    roundtrip(&event);

    let ready = WorkerEvent::Ready {
        generation: Some(1),
        devices: vec![],
        threads: 4,
        cpu_name: "CPU".into(),
        total_ram: 1024,
        models: vec![],
    };
    assert_eq!(ready.request_id(), None);
    assert_eq!(ready.generation(), Some(1));
    roundtrip(&ready);
}
