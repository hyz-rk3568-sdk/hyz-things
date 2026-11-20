-- A resend after a dropped response reuses its request id; the server must
-- accept each user turn once per question.
CREATE TABLE ai_practice_agent_requests (
    module TEXT NOT NULL,
    session_id TEXT NOT NULL,
    question_no INTEGER NOT NULL,
    request_id TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (module, session_id, question_no, request_id)
);
