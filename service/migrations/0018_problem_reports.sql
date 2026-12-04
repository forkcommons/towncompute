-- "Report a problem" from inside the product (pilot kit item 5.4).
--
-- Any signed-in person (member, guest or staff) may send one short report.
-- Reports carry the page and the browser's user agent, never chat content.
-- Staff see them in the dashboard and mark them done. `reports_email_at`
-- remembers the last summary email so staff get at most one per 15 minutes.

CREATE TABLE problem_reports (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id    uuid REFERENCES people(id) ON DELETE SET NULL,
    role         text NOT NULL,
    page         text NOT NULL,
    message      text NOT NULL,
    contact_ok   boolean NOT NULL DEFAULT false,
    app_version  text,
    user_agent   text,
    created_at   timestamptz NOT NULL DEFAULT now(),
    status       text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done')),
    done_at      timestamptz,
    done_by      uuid REFERENCES people(id) ON DELETE SET NULL
);

CREATE INDEX problem_reports_created_at_idx ON problem_reports (created_at DESC);
CREATE INDEX problem_reports_person_time_idx ON problem_reports (person_id, created_at DESC);
CREATE INDEX problem_reports_open_idx ON problem_reports (status) WHERE status = 'open';

ALTER TABLE org_settings ADD COLUMN reports_email_at timestamptz;
