-- Games number the events of a session. The highest number seen so far tells apart
-- new events from those that were sent again after a lost answer.
-- Depends on: 0008_sessions

ALTER TABLE analytics.sessions ADD COLUMN last_seq INTEGER NOT NULL DEFAULT 0;
