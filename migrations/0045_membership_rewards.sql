-- Leave every existing site's rate and balance untouched. New earning rules
-- and discounts require an explicit opt-in even where renewals are enabled.
ALTER TABLE site_rules
    ADD COLUMN checkin_points integer NOT NULL DEFAULT 0 CHECK (checkin_points BETWEEN 0 AND 1000000),
    ADD COLUMN streak_bonus integer NOT NULL DEFAULT 0 CHECK (streak_bonus BETWEEN 0 AND 1000000),
    ADD COLUMN listen_minutes integer NOT NULL DEFAULT 30 CHECK (listen_minutes BETWEEN 1 AND 1440),
    ADD COLUMN listen_points integer NOT NULL DEFAULT 0 CHECK (listen_points BETWEEN 0 AND 1000000),
    ADD COLUMN weekly_bonus integer NOT NULL DEFAULT 0 CHECK (weekly_bonus BETWEEN 0 AND 1000000),
    ADD COLUMN week_discount integer NOT NULL DEFAULT 0 CHECK (week_discount BETWEEN 0 AND 90),
    ADD COLUMN month_discount integer NOT NULL DEFAULT 0 CHECK (month_discount BETWEEN 0 AND 90),
    ADD COLUMN year_discount integer NOT NULL DEFAULT 0 CHECK (year_discount BETWEEN 0 AND 90),
    ADD CHECK (checkin_points>0 OR streak_bonus=0),
    ADD CHECK (listen_points>0 OR weekly_bonus=0);

-- Keep a single immutable ledger. The site day and task identify a claim
-- across devices and retries regardless of the idempotency key.
ALTER TABLE membership_point_events
    ADD COLUMN reward_date date,
    ADD COLUMN reward_step integer,
    ADD COLUMN reward_bonus integer,
    DROP CONSTRAINT membership_point_events_check,
    ADD CONSTRAINT membership_point_event_shape CHECK (
        CASE WHEN kind IN ('checkin','listening') THEN
            actor=user_id AND reward_date IS NOT NULL AND reward_step IS NOT NULL
            AND reward_step>=1 AND (kind<>'listening' OR reward_step<=7)
            AND reward_bonus IS NOT NULL AND reward_bonus BETWEEN 0 AND 1000000
            AND delta>reward_bonus AND delta-reward_bonus<=1000000
            AND reason IS NOT NULL AND days IS NULL AND max_points IS NULL
            AND membership_expires_at IS NULL
        ELSE reward_date IS NULL AND reward_step IS NULL AND reward_bonus IS NULL AND
            CASE kind
            WHEN 'adjust' THEN delta<>0 AND reason IS NOT NULL AND days IS NULL
                AND max_points IS NULL AND membership_expires_at IS NULL
            WHEN 'renew' THEN delta<0 AND reason IS NULL AND days IS NOT NULL
                AND max_points IS NOT NULL AND -delta<=max_points AND membership_expires_at IS NOT NULL
            WHEN 'extend' THEN delta=0 AND reason IS NULL AND days IS NOT NULL
                AND max_points IS NULL AND membership_expires_at IS NOT NULL
            ELSE false END
        END
    );
CREATE UNIQUE INDEX membership_daily_claim
    ON membership_point_events(user_id,kind,reward_date) WHERE reward_date IS NOT NULL;
CREATE INDEX membership_events_by_time ON membership_point_events(created_at);
CREATE INDEX playback_user_listening_time ON playback_events(user_id,committed_at)
    INCLUDE (listened_ms) WHERE entry IS NOT NULL;
