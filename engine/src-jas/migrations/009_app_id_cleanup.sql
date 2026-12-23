CREATE TABLE app_id_cleanup (
    account_id TEXT PRIMARY KEY NOT NULL REFERENCES apple_accounts(id) ON DELETE CASCADE
);
