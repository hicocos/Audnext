CREATE TABLE mail_templates (
    kind text PRIMARY KEY CHECK (kind IN
        ('verify', 'welcome', 'renewed', 'expiring', 'expired', 'grace_ending', 'feedback', 'test')),
    subject text NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 160 AND subject !~ '[[:cntrl:]]'),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 4000)
);
