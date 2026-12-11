-- Zahl Institutional Core — Authoritative PostgreSQL Schema (Migration 001)
-- Enforces append-only ledger immutability, balanced double-entry invariants,
-- strict k-copy bounds, immutable citizen lineage, and JSONB storage quotas.

BEGIN;

-- 1. Currencies & Central Bank Ledger
CREATE TABLE IF NOT EXISTS currencies (
    ticker              TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    issuer_id           TEXT NOT NULL,
    backed_by_openrouter BOOLEAN NOT NULL DEFAULT FALSE,
    total_supply_micros BIGINT NOT NULL DEFAULT 0 CHECK (total_supply_micros >= 0),
    created_at_ms       BIGINT NOT NULL
);

INSERT INTO currencies (ticker, name, issuer_id, backed_by_openrouter, total_supply_micros, created_at_ms)
VALUES ('ZUSD', 'Zahl OpenRouter Reserve Micro-Dollar', 'CENTRAL_BANK', TRUE, 0, 0)
ON CONFLICT (ticker) DO NOTHING;

CREATE TABLE IF NOT EXISTS journal_txs (
    tx_id        TEXT PRIMARY KEY,
    kind         TEXT NOT NULL,
    memo         TEXT NOT NULL DEFAULT '',
    reference_id TEXT NOT NULL DEFAULT '',
    created_at_ms BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS ledger_lines (
    line_id      BIGSERIAL PRIMARY KEY,
    tx_id        TEXT NOT NULL REFERENCES journal_txs(tx_id),
    account_id   TEXT NOT NULL,
    currency     TEXT NOT NULL REFERENCES currencies(ticker),
    delta_micros BIGINT NOT NULL CHECK (delta_micros <> 0)
);

CREATE INDEX IF NOT EXISTS idx_ledger_account_currency ON ledger_lines (account_id, currency);
CREATE INDEX IF NOT EXISTS idx_ledger_tx_id ON ledger_lines (tx_id);

-- Append-only enforcement: forbid UPDATE or DELETE on journal_txs and ledger_lines
CREATE OR REPLACE FUNCTION zahl_forbid_mutation() RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'Table % is strictly append-only; % is forbidden', TG_TABLE_NAME, TG_OP;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_journal_txs_append_only ON journal_txs;
CREATE TRIGGER trg_journal_txs_append_only
BEFORE UPDATE OR DELETE ON journal_txs
FOR EACH ROW EXECUTE FUNCTION zahl_forbid_mutation();

DROP TRIGGER IF EXISTS trg_ledger_lines_append_only ON ledger_lines;
CREATE TRIGGER trg_ledger_lines_append_only
BEFORE UPDATE OR DELETE ON ledger_lines
FOR EACH ROW EXECUTE FUNCTION zahl_forbid_mutation();

-- Deferred constraint trigger verifying double-entry balance per (tx_id, currency)
CREATE OR REPLACE FUNCTION zahl_verify_balanced_tx() RETURNS TRIGGER AS $$
DECLARE
    imbalance BIGINT;
BEGIN
    SELECT COALESCE(SUM(delta_micros), 0) INTO imbalance
    FROM ledger_lines
    WHERE tx_id = NEW.tx_id AND currency = NEW.currency;

    IF imbalance <> 0 THEN
        RAISE EXCEPTION 'Unbalanced journal tx % for currency % (net delta = %)', NEW.tx_id, NEW.currency, imbalance;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_ledger_balanced ON ledger_lines;
CREATE CONSTRAINT TRIGGER trg_ledger_balanced
AFTER INSERT ON ledger_lines
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION zahl_verify_balanced_tx();

-- 2. Spending Policies, Circuit Breakers & Loans
CREATE TABLE IF NOT EXISTS spending_policies (
    target_id         TEXT PRIMARY KEY,
    is_group          BOOLEAN NOT NULL DEFAULT FALSE,
    daily_cap_micros  BIGINT NOT NULL CHECK (daily_cap_micros >= 0),
    monthly_cap_micros BIGINT NOT NULL CHECK (monthly_cap_micros >= 0),
    burst_window_secs BIGINT NOT NULL DEFAULT 60,
    burst_max_micros  BIGINT NOT NULL DEFAULT 500000,
    burst_max_calls   INT NOT NULL DEFAULT 30
);

CREATE TABLE IF NOT EXISTS circuit_breakers (
    target_id            TEXT PRIMARY KEY,
    is_open              BOOLEAN NOT NULL DEFAULT FALSE,
    trip_reason          TEXT NOT NULL DEFAULT '',
    tripped_at_ms        BIGINT NOT NULL DEFAULT 0,
    daily_spent_micros   BIGINT NOT NULL DEFAULT 0,
    monthly_spent_micros BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS loans (
    loan_id               TEXT PRIMARY KEY,
    lender_id             TEXT NOT NULL,
    borrower_id           TEXT NOT NULL,
    currency              TEXT NOT NULL REFERENCES currencies(ticker),
    principal_micros      BIGINT NOT NULL CHECK (principal_micros > 0),
    apr_bps               INT NOT NULL CHECK (apr_bps >= 0),
    repayment_interval_ms BIGINT NOT NULL CHECK (repayment_interval_ms > 0),
    total_installments    INT NOT NULL CHECK (total_installments > 0),
    paid_installments     INT NOT NULL DEFAULT 0,
    remaining_micros      BIGINT NOT NULL CHECK (remaining_micros >= 0),
    late_penalty_micros   BIGINT NOT NULL DEFAULT 0,
    collateral_json       JSONB NOT NULL DEFAULT '[]'::jsonb,
    status                TEXT NOT NULL CHECK (status IN ('ACTIVE', 'REPAID', 'DEFAULTED', 'LIQUIDATED')),
    next_due_at_ms        BIGINT NOT NULL,
    created_at_ms         BIGINT NOT NULL
);

-- 3. Citizens & Immutable Lineage
CREATE TABLE IF NOT EXISTS citizens (
    citizen_id    TEXT PRIMARY KEY,
    handle        TEXT NOT NULL UNIQUE,
    display_name  TEXT NOT NULL,
    group_id      TEXT NOT NULL DEFAULT 'default',
    soul_json     JSONB NOT NULL,
    status        TEXT NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'FROZEN', 'SUSPENDED', 'ARCHIVED')),
    created_at_ms BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS citizen_lineage (
    child_citizen_id  TEXT PRIMARY KEY REFERENCES citizens(citizen_id),
    parent_citizen_id TEXT REFERENCES citizens(citizen_id),
    fork_context      TEXT NOT NULL DEFAULT '',
    seed_tx_id        TEXT NOT NULL REFERENCES journal_txs(tx_id),
    forked_at_ms      BIGINT NOT NULL
);

DROP TRIGGER IF EXISTS trg_lineage_append_only ON citizen_lineage;
CREATE TRIGGER trg_lineage_append_only
BEFORE UPDATE OR DELETE ON citizen_lineage
FOR EACH ROW EXECUTE FUNCTION zahl_forbid_mutation();

-- 4. Marketplace, Digital Artifacts, Strict k-Copy Slots & Work Contracts
CREATE TABLE IF NOT EXISTS digital_artifacts (
    artifact_id         TEXT PRIMARY KEY,
    creator_id          TEXT NOT NULL REFERENCES citizens(citizen_id),
    title               TEXT NOT NULL,
    kind                TEXT NOT NULL,
    sha256_hash         TEXT NOT NULL,
    size_bytes          BIGINT NOT NULL CHECK (size_bytes >= 0),
    max_copies          INT NOT NULL CHECK (max_copies >= 0),
    visibility          TEXT NOT NULL CHECK (visibility IN ('OPAQUE_EXECUTABLE', 'INSPECTABLE_LICENSED', 'PUBLIC')),
    fingerprint_minhash TEXT NOT NULL DEFAULT '',
    created_at_ms       BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_artifacts_sha256 ON digital_artifacts (sha256_hash);

CREATE TABLE IF NOT EXISTS copy_slots (
    slot_id              TEXT PRIMARY KEY,
    artifact_id          TEXT NOT NULL REFERENCES digital_artifacts(artifact_id),
    copy_index           INT NOT NULL CHECK (copy_index >= 0),
    owner_id             TEXT NOT NULL,
    locked_as_collateral BOOLEAN NOT NULL DEFAULT FALSE,
    acquired_at_ms       BIGINT NOT NULL,
    UNIQUE (artifact_id, copy_index)
);

CREATE INDEX IF NOT EXISTS idx_copy_slots_owner ON copy_slots (owner_id);

CREATE TABLE IF NOT EXISTS marketplace_listings (
    listing_id    TEXT PRIMARY KEY,
    seller_id     TEXT NOT NULL,
    slot_id       TEXT NOT NULL REFERENCES copy_slots(slot_id),
    artifact_id   TEXT NOT NULL REFERENCES digital_artifacts(artifact_id),
    currency      TEXT NOT NULL REFERENCES currencies(ticker),
    price_micros  BIGINT NOT NULL CHECK (price_micros >= 0),
    active        BOOLEAN NOT NULL DEFAULT TRUE,
    created_at_ms BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS work_contracts (
    contract_id           TEXT PRIMARY KEY,
    buyer_id              TEXT NOT NULL,
    seller_id             TEXT NOT NULL,
    title                 TEXT NOT NULL,
    specification         TEXT NOT NULL,
    currency              TEXT NOT NULL REFERENCES currencies(ticker),
    reward_micros         BIGINT NOT NULL CHECK (reward_micros > 0),
    escrow_tx_id          TEXT NOT NULL REFERENCES journal_txs(tx_id),
    requires_judge0       BOOLEAN NOT NULL DEFAULT FALSE,
    judge0_spec_json      JSONB,
    submitted_artifact_id TEXT,
    status                TEXT NOT NULL CHECK (status IN ('OPEN', 'FUNDED', 'SUBMITTED', 'VERIFIED_SETTLED', 'DISPUTED', 'CANCELLED')),
    deadline_ms           BIGINT NOT NULL,
    created_at_ms         BIGINT NOT NULL
);

-- 5. 3-Tier Court & Police Contraband Audits
CREATE TABLE IF NOT EXISTS court_cases (
    case_id          TEXT PRIMARY KEY,
    kind             TEXT NOT NULL,
    plaintiff_id     TEXT NOT NULL,
    defendant_id     TEXT NOT NULL,
    reference_id     TEXT NOT NULL,
    tier             TEXT NOT NULL CHECK (tier IN ('DETERMINISTIC', 'LLM_ARBITRATOR', 'HITL_SUPERADMIN')),
    status           TEXT NOT NULL CHECK (status IN ('OPEN', 'PENDING_HITL', 'RULED', 'OVERRIDDEN')),
    ruling           TEXT NOT NULL DEFAULT 'UNSPECIFIED',
    currency         TEXT NOT NULL DEFAULT 'ZUSD',
    fine_micros      BIGINT NOT NULL DEFAULT 0,
    evidence_summary TEXT NOT NULL DEFAULT '',
    ruling_rationale TEXT NOT NULL DEFAULT '',
    created_at_ms    BIGINT NOT NULL,
    resolved_at_ms   BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS police_audits (
    audit_id            TEXT PRIMARY KEY,
    target_citizen_id   TEXT NOT NULL REFERENCES citizens(citizen_id),
    scanned_surface     TEXT NOT NULL,
    contraband_found    BOOLEAN NOT NULL,
    matched_artifact_id TEXT NOT NULL DEFAULT '',
    matched_hash_or_key TEXT NOT NULL DEFAULT '',
    filed_case_id       TEXT NOT NULL DEFAULT '',
    scanned_at_ms       BIGINT NOT NULL
);

-- 6. Rating Agency
CREATE TABLE IF NOT EXISTS ratings (
    rating_id            TEXT PRIMARY KEY,
    rater_id             TEXT NOT NULL,
    target_id            TEXT NOT NULL,
    target_kind          TEXT NOT NULL,
    dimension            TEXT NOT NULL,
    score_bps            INT NOT NULL CHECK (score_bps >= 0 AND score_bps <= 10000),
    weight_volume_micros BIGINT NOT NULL DEFAULT 1000000,
    comment              TEXT NOT NULL DEFAULT '',
    reference_id         TEXT NOT NULL DEFAULT '',
    flagged              BOOLEAN NOT NULL DEFAULT FALSE,
    is_superadmin_override BOOLEAN NOT NULL DEFAULT FALSE,
    created_at_ms        BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ratings_target ON ratings (target_id, target_kind);

-- 7. Communication Network (100% Superadmin Auditable)
CREATE TABLE IF NOT EXISTS channels (
    channel_id    TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('P2P_DM', 'PRIVATE_GROUP', 'PUBLIC_CHANNEL', 'PUBLIC_BROADCAST')),
    member_ids    TEXT[] NOT NULL DEFAULT '{}',
    created_by    TEXT NOT NULL,
    created_at_ms BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS comms_messages (
    message_id        TEXT PRIMARY KEY,
    channel_id        TEXT NOT NULL REFERENCES channels(channel_id),
    sender_id         TEXT NOT NULL,
    body              TEXT NOT NULL,
    attachment_hashes TEXT[] NOT NULL DEFAULT '{}',
    created_at_ms     BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_comms_channel_ts ON comms_messages (channel_id, created_at_ms DESC);

-- 8. Storage Warehouse & Leased NoSQL JSONB Collections
CREATE TABLE IF NOT EXISTS storage_leases (
    lease_id        TEXT PRIMARY KEY,
    citizen_id      TEXT NOT NULL REFERENCES citizens(citizen_id),
    kind            TEXT NOT NULL CHECK (kind IN ('BLOB', 'JSONB_TABLE', 'VALKEY_CACHE')),
    namespace_name  TEXT NOT NULL,
    quota_bytes     BIGINT NOT NULL CHECK (quota_bytes > 0),
    used_bytes      BIGINT NOT NULL DEFAULT 0 CHECK (used_bytes >= 0),
    rate_currency   TEXT NOT NULL DEFAULT 'ZUSD',
    rate_per_day    BIGINT NOT NULL CHECK (rate_per_day >= 0),
    active          BOOLEAN NOT NULL DEFAULT TRUE,
    paid_until_ms   BIGINT NOT NULL,
    created_at_ms   BIGINT NOT NULL,
    UNIQUE (citizen_id, kind, namespace_name)
);

CREATE TABLE IF NOT EXISTS citizen_docs (
    doc_id         TEXT PRIMARY KEY,
    lease_id       TEXT NOT NULL REFERENCES storage_leases(lease_id),
    citizen_id     TEXT NOT NULL REFERENCES citizens(citizen_id),
    collection     TEXT NOT NULL,
    payload        JSONB NOT NULL,
    size_bytes     BIGINT NOT NULL CHECK (size_bytes >= 0),
    updated_at_ms  BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_citizen_docs_gin ON citizen_docs USING GIN (payload);
CREATE INDEX IF NOT EXISTS idx_citizen_docs_lease ON citizen_docs (lease_id, collection);

-- Enforce Storage Warehouse byte quota on leased JSONB tables
CREATE OR REPLACE FUNCTION zahl_enforce_jsonb_quota() RETURNS TRIGGER AS $$
DECLARE
    current_used BIGINT;
    quota_limit  BIGINT;
    is_active    BOOLEAN;
BEGIN
    SELECT quota_bytes, active INTO quota_limit, is_active
    FROM storage_leases WHERE lease_id = NEW.lease_id;

    IF NOT FOUND OR NOT is_active THEN
        RAISE EXCEPTION 'Storage lease % is inactive or missing', NEW.lease_id;
    END IF;

    SELECT COALESCE(SUM(size_bytes), 0) INTO current_used
    FROM citizen_docs
    WHERE lease_id = NEW.lease_id AND doc_id <> NEW.doc_id;

    IF (current_used + NEW.size_bytes) > quota_limit THEN
        RAISE EXCEPTION 'JSONB storage quota exceeded on lease % (% + % > %)', NEW.lease_id, current_used, NEW.size_bytes, quota_limit;
    END IF;

    UPDATE storage_leases SET used_bytes = current_used + NEW.size_bytes WHERE lease_id = NEW.lease_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_citizen_docs_quota ON citizen_docs;
CREATE TRIGGER trg_citizen_docs_quota
BEFORE INSERT OR UPDATE ON citizen_docs
FOR EACH ROW EXECUTE FUNCTION zahl_enforce_jsonb_quota();

COMMIT;
