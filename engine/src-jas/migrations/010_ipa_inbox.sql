CREATE TABLE ipa_inbox (
    name TEXT PRIMARY KEY NOT NULL,
    fingerprint TEXT NOT NULL,
    package_id TEXT,
    error TEXT
);
