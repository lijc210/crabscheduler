ALTER TABLE runtime_settings ADD COLUMN webhook_defaults TEXT NOT NULL
    DEFAULT '{"webhookId":null,"events":["started","succeeded","failed"]}';
