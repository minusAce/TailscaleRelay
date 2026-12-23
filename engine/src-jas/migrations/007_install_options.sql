ALTER TABLE apps ADD COLUMN use_main_profile INTEGER NOT NULL DEFAULT 0 CHECK (use_main_profile IN (0, 1));
ALTER TABLE jobs ADD COLUMN use_main_profile INTEGER CHECK (use_main_profile IN (0, 1));
ALTER TABLE jobs ADD COLUMN usb_only INTEGER NOT NULL DEFAULT 0 CHECK (usb_only IN (0, 1));
