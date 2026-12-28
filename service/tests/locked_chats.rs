//! Locked chat history: the saved chats of members and guests can be opened
//! only with a key the hub does not have. Staff chats stay readable.
//!
//! The strongest check here is a plain-text `pg_dump` of the whole database:
//! it must hold no word of a member's or guest's chat. A staff chat in the same
//! dump proves that the search finds text that is there.

mod common;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use common::{env_var, fake_provider, fresh_database, serve, state, FakeProvider, Reply};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use towncompute_service::auth::{create_session, create_staff, hash_password};
use uuid::Uuid;

const PASSWORD: &str = "member password";
const COOKIE: reqwest::header::HeaderName = reqwest::header::COOKIE;

struct TestEnv {
    addr: SocketAddr,
    db_url: String,
    pool: PgPool,
    lucid: FakeProvider,
}

/// Each test gets its own database, so a dump holds only that test's text.
async fn test_env() -> TestEnv {
    common::runtime()
        .spawn(async {
            let (_, db_url) = fresh_database(&env_var("TEST_DATABASE_URL")).await;
            let pool = sqlx::postgres::PgPoolOptions::new()
                .max_connections(4)
                .connect(&db_url)
                .await
                .expect("connect to test database");
            let lucid = fake_provider(Reply::chat_stream(&["Hello", " from lucid"])).await;
            sqlx::query(
                "UPDATE org_settings SET lucid_base_url = $1, keep_chat_history = true WHERE id",
            )
            .bind(lucid.url())
            .execute(&pool)
            .await
            .expect("point lucid at the fake");
            let addr = serve(state(&pool, &lucid.url())).await;
            TestEnv {
                addr,
                db_url,
                pool,
                lucid,
            }
        })
        .await
        .expect("test environment")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

struct Person {
    id: Uuid,
    email: String,
    cookie: String,
}

impl TestEnv {
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    async fn session(&self, id: Uuid) -> String {
        let token = create_session(&self.pool, id).await.expect("session");
        format!("tc_session={token}")
    }

    /// A signed-in member or guest who accepted the notice. No key yet.
    async fn person(&self, role: &str) -> Person {
        let email = format!("{role}-{}@example.test", Uuid::new_v4());
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO people (display_name, email, role, notice_accepted_version) \
             VALUES ('Test Person', $1, $2, \
                     (SELECT member_notice_version FROM org_settings WHERE id)) RETURNING id",
        )
        .bind(&email)
        .bind(role)
        .fetch_one(&self.pool)
        .await
        .expect("person");
        sqlx::query("INSERT INTO accounts (person_id, kind, status) VALUES ($1, $2, 'active')")
            .bind(id)
            .bind(role)
            .execute(&self.pool)
            .await
            .expect("account");
        if role == "member" {
            sqlx::query(
                "INSERT INTO member_credentials (person_id, password_hash) VALUES ($1, $2)",
            )
            .bind(id)
            .bind(hash_password(PASSWORD).expect("hash"))
            .execute(&self.pool)
            .await
            .expect("credential");
        }
        let cookie = self.session(id).await;
        Person { id, email, cookie }
    }

    async fn locked_person(&self, role: &str) -> Person {
        let person = self.person(role).await;
        let password = (role == "member").then_some(PASSWORD);
        common::lock_chats(self.addr, &person.cookie, password).await;
        person
    }

    async fn staff(&self) -> Person {
        let email = format!("staff-{}@example.test", Uuid::new_v4());
        let id = create_staff(&self.pool, &email, "Test Admin", "staff password 1")
            .await
            .expect("staff");
        let cookie = self.session(id).await;
        Person { id, email, cookie }
    }

    async fn post(&self, cookie: &str, path: &str, body: Value) -> reqwest::Response {
        client()
            .post(self.url(path))
            .header(COOKIE, cookie)
            .json(&body)
            .send()
            .await
            .expect("post")
    }

    async fn get(&self, cookie: &str, path: &str) -> Value {
        let response = client()
            .get(self.url(path))
            .header(COOKIE, cookie)
            .send()
            .await
            .expect("get");
        assert_eq!(response.status(), 200, "GET {path}");
        response.json().await.expect("json")
    }

    async fn new_chat(&self, cookie: &str) -> Uuid {
        let response = self.post(cookie, "/me/chats", json!({})).await;
        assert_eq!(response.status(), 201, "chat created");
        let chat: Value = response.json().await.expect("chat");
        chat["id"].as_str().expect("id").parse().expect("uuid")
    }

    /// Send exactly this body, without what the page would add.
    async fn send_raw(&self, cookie: &str, chat: Uuid, body: Value) -> reqwest::Response {
        self.post(cookie, &format!("/me/chats/{chat}/messages"), body)
            .await
    }

    async fn ask(&self, cookie: &str, chat: Uuid, body: Value) -> String {
        let body = common::page_body(self.addr, cookie, chat, body).await;
        let response = self.send_raw(cookie, chat, body).await;
        assert_eq!(response.status(), 200, "question accepted");
        response.text().await.expect("stream")
    }

    fn found(&self, words: &[&str]) -> Vec<String> {
        common::words_in_dump(&common::plain_dump(&self.db_url), words)
    }

    async fn count(&self, sql: &str, person: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(person)
            .fetch_one(&self.pool)
            .await
            .expect("count")
    }

    /// Accept an invite and return the new session's cookie.
    async fn accept(&self, path: &str, invite: Value, password: &str) -> String {
        let body = json!({ "token": invite["token"], "name": "Test Person", "password": password });
        let accepted = self.post("", path, body).await;
        assert_eq!(accepted.status(), 200);
        accepted.headers()[reqwest::header::SET_COOKIE]
            .to_str()
            .expect("cookie")
            .split(';')
            .next()
            .expect("cookie")
            .to_string()
    }

    /// The newest records log line about this person: its action and count.
    async fn last_record(&self, person: Uuid) -> (String, i32) {
        sqlx::query_as(
            "SELECT action, chat_count FROM records_log WHERE person_id = $1 \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(person)
        .fetch_one(&self.pool)
        .await
        .expect("records log line")
    }

    /// An old chat from before the update: plain title, question, answer and
    /// sources.
    async fn old_plain_chat(&self, person: Uuid, title: &str, deleted: bool) -> Uuid {
        let chat: Uuid = sqlx::query_scalar(
            "INSERT INTO chats (person_id, title, deleted_at) \
             VALUES ($1, $2, CASE WHEN $3 THEN now() END) RETURNING id",
        )
        .bind(person)
        .bind(title)
        .bind(deleted)
        .fetch_one(&self.pool)
        .await
        .expect("old chat");
        sqlx::query(
            "INSERT INTO chat_messages (chat_id, role, content, sources, created_at) VALUES \
             ($1, 'user', 'OLDQUESTION about rent', NULL, now() - interval '2 minutes'), \
             ($1, 'assistant', 'OLDANSWER about rent', $2, now() - interval '1 minute')",
        )
        .bind(chat)
        .bind(json!([{ "n": 1, "title": "OLDSOURCE", "url": "https://oldsource.example/", "snippet": "OLDSNIPPET" }]))
        .execute(&self.pool)
        .await
        .expect("old messages");
        chat
    }
}

async fn code_of(response: reqwest::Response) -> (u16, String) {
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap_or_default();
    (status, body["code"].as_str().unwrap_or("").to_string())
}

const CHATS: &str = "SELECT count(*) FROM chats WHERE person_id = $1";
const START_OVER: &str = "/me/chat-key/start-over";
const KEYS: &str = "SELECT count(*) FROM chat_keys WHERE person_id = $1";
const PLAIN_MESSAGES: &str =
    "SELECT count(*) FROM chat_messages m JOIN chats c ON c.id = m.chat_id \
     WHERE c.person_id = $1 AND NOT m.sealed";

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_dump_holds_no_word_of_a_member_or_guest_chat() {
    let env = test_env().await;
    for (role, question, answer) in [
        ("member", "MEMBERQUESTION on my lease", "MEMBERANSWER text"),
        ("guest", "GUESTQUESTION on my lease", "GUESTANSWER text"),
    ] {
        let person = env.locked_person(role).await;
        env.lucid.set_reply(Reply::chat_stream(&[answer]));
        let chat = env.new_chat(&person.cookie).await;
        env.ask(&person.cookie, chat, json!({ "content": question }))
            .await;
        let read = common::read_chat(env.addr, &person.cookie, chat)
            .await
            .expect("chat");
        assert_eq!(read["title"], question);
        assert_eq!(read["messages"][0]["content"], question);
        assert_eq!(read["messages"][1]["content"], answer);
    }
    // The control: the same search finds a staff chat, which is not locked.
    let staff = env.staff().await;
    env.lucid
        .set_reply(Reply::chat_stream(&["STAFFANSWER text"]));
    let chat = env.new_chat(&staff.cookie).await;
    env.ask(&staff.cookie, chat, json!({ "content": "STAFFQUESTION" }))
        .await;
    assert_eq!(
        env.found(&["STAFFQUESTION", "STAFFANSWER"]),
        ["plain: STAFFQUESTION", "plain: STAFFANSWER"]
    );
    assert_eq!(
        env.found(&[
            "MEMBERQUESTION",
            "MEMBERANSWER",
            "GUESTQUESTION",
            "GUESTANSWER",
            "my lease"
        ]),
        Vec::<String>::new()
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn nothing_is_saved_without_a_key() {
    let env = test_env().await;
    for role in ["member", "guest"] {
        let person = env.person(role).await;
        let created = env.post(&person.cookie, "/me/chats", json!({})).await;
        assert_eq!(code_of(created).await, (409, "chat_key_required".into()));
        assert_eq!(env.count(CHATS, person.id).await, 0);

        // A chat from before the update takes no new question either.
        let old = env.old_plain_chat(person.id, "Old", false).await;
        let sent = env
            .send_raw(&person.cookie, old, json!({ "content": "NOKEY" }))
            .await;
        assert_eq!(code_of(sent).await, (409, "chat_key_required".into()));
    }
    assert_eq!(env.lucid.chat_count(), 0, "the AI was not asked");
    assert_eq!(env.found(&["NOKEY"]), Vec::<String>::new());
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn old_plain_chats_are_locked_in_one_step() {
    let env = test_env().await;
    let member = env.person("member").await;
    let staff = env.staff().await;
    let chat = env.old_plain_chat(member.id, "OLDTITLE", false).await;
    // Marked deleted by an old version, but its text is still stored.
    env.old_plain_chat(member.id, "OLDHIDDEN", true).await;
    let words = [
        "OLDTITLE",
        "OLDHIDDEN",
        "OLDQUESTION",
        "OLDANSWER",
        "OLDSOURCE",
        "OLDSNIPPET",
    ];
    assert_eq!(env.found(&words).len(), words.len(), "plain before");
    let settings = env.get(&staff.cookie, "/admin/records/settings").await;
    assert_eq!(settings["people_not_locked"], 1);

    // The hub checks the password before it stores a key.
    let wrong = common::try_lock_chats(env.addr, &member.cookie, Some("not my password")).await;
    assert_eq!(code_of(wrong).await, (403, "wrong_password".into()));
    assert_eq!(env.count(KEYS, member.id).await, 0);

    // When one row cannot be locked, nothing changes: no key and no lost chat.
    sqlx::raw_sql(
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RAISE EXCEPTION 'refused'; END $$; \
         CREATE TRIGGER refuse BEFORE UPDATE ON chat_messages \
             FOR EACH ROW WHEN (OLD.role = 'assistant') EXECUTE FUNCTION refuse()",
    )
    .execute(&env.pool)
    .await
    .expect("trigger");
    let failed = common::try_lock_chats(env.addr, &member.cookie, Some(PASSWORD)).await;
    assert_eq!(failed.status(), 500);
    assert_eq!(env.count(KEYS, member.id).await, 0);
    assert_eq!(env.count(PLAIN_MESSAGES, member.id).await, 4);
    sqlx::raw_sql("DROP TRIGGER refuse ON chat_messages")
        .execute(&env.pool)
        .await
        .expect("drop trigger");

    common::lock_chats(env.addr, &member.cookie, Some(PASSWORD)).await;
    assert_eq!(env.found(&words), Vec::<String>::new());
    let read = common::read_chat(env.addr, &member.cookie, chat)
        .await
        .expect("chat");
    assert_eq!(read["title"], "OLDTITLE");
    assert_eq!(read["messages"][0]["content"], "OLDQUESTION about rent");
    assert_eq!(read["messages"][1]["content"], "OLDANSWER about rent");
    assert_eq!(read["messages"][1]["sources"][0]["title"], "OLDSOURCE");
    let settings = env.get(&staff.cookie, "/admin/records/settings").await;
    assert_eq!(settings["people_not_locked"], 0);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_key_is_never_replaced_and_staff_get_none() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let again = common::try_lock_chats(env.addr, &member.cookie, Some(PASSWORD)).await;
    assert_eq!(code_of(again).await, (409, "chat_key_exists".into()));

    let staff = env.staff().await;
    let refused = common::try_lock_chats(env.addr, &staff.cookie, Some("staff password 1")).await;
    assert_eq!(refused.status(), 403, "staff chats are never locked");

    // A member needs both locked copies, and a guest sends none.
    let public_key = env.get(&member.cookie, "/me/chat-key").await["public_key"].clone();
    let bare = env.person("member").await;
    let body = json!({ "public_key": public_key, "password": PASSWORD });
    let refused = env.post(&bare.cookie, "/me/chat-key", body).await;
    assert_eq!(refused.status(), 400);
    let guest = env.person("guest").await;
    let body = json!({ "public_key": public_key, "recovery_locked": common::recovery_copy() });
    let refused = env.post(&guest.cookie, "/me/chat-key", body).await;
    assert_eq!(refused.status(), 400);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn wrong_passwords_for_the_key_count_toward_the_sign_in_lock() {
    let env = test_env().await;
    let member = env.person("member").await;
    let mut last = (0, String::new());
    for _ in 0..30 {
        let tried = common::try_lock_chats(env.addr, &member.cookie, Some("guess")).await;
        last = code_of(tried).await;
        if last.0 == 429 {
            break;
        }
    }
    assert_eq!(last, (429, "locked".into()));
    let right = common::try_lock_chats(env.addr, &member.cookie, Some(PASSWORD)).await;
    assert_eq!(right.status(), 429, "locked even with the right password");

    let member = env.person("member").await;
    let path = "/me/chat-key/password";
    let ip = "203.0.113.9";
    for (password, status) in [("guess", 403), (PASSWORD, 200)] {
        let checked = client()
            .post(env.url(path))
            .header(COOKIE, &member.cookie)
            .header("x-forwarded-for", ip)
            .json(&json!({ "password": password }))
            .send()
            .await
            .expect("check");
        assert_eq!(checked.status(), status);
    }
    // A guest has no password, so no password is ever right.
    let guest = env.person("guest").await;
    let body = json!({ "password": "" });
    assert_eq!(env.post(&guest.cookie, path, body).await.status(), 403);
}

/// Reset the password with an emailed link and sign in with the new one.
async fn reset_password(env: &TestEnv, person: &Person, password: &str) -> String {
    let token = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO password_resets (person_id, token_hash, expires_at) \
         VALUES ($1, $2, now() + interval '1 hour')",
    )
    .bind(person.id)
    .bind(Sha256::digest(token.as_bytes()).to_vec())
    .execute(&env.pool)
    .await
    .expect("reset row");
    let body = json!({ "token": token, "password": password });
    let reset = env.post("", "/auth/reset-password", body).await;
    assert_eq!(reset.status(), 200, "password reset");
    let body = json!({ "email": person.email, "password": password });
    let login = env.post("", "/auth/login", body).await;
    assert_eq!(login.status(), 200, "sign in with the new password");
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()
        .expect("cookie");
    cookie.split(';').next().expect("pair").to_string()
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn after_an_email_reset_the_code_keeps_the_chats() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let chat = env.new_chat(&member.cookie).await;
    env.ask(&member.cookie, chat, json!({ "content": "Keep me" }))
        .await;
    let before = env.get(&member.cookie, "/me/chat-key").await;

    let cookie = reset_password(&env, &member, "a new password").await;
    let view = env.get(&cookie, "/me/chat-key").await;
    assert_eq!(view, before, "the key and both copies are still there");
    assert_eq!(view["locked_chats"], 1);

    // The page opened the key with the code and locks it with the new password.
    let relock = |password: &str, public_key: &Value| {
        let mut copy = common::password_copy();
        copy["ops"] = json!(4);
        client()
            .put(env.url("/me/chat-key/password"))
            .header(COOKIE, &cookie)
            .json(
                &json!({ "password": password, "public_key": public_key, "password_locked": copy }),
            )
            .send()
    };
    let wrong = relock(PASSWORD, &view["public_key"]).await.expect("relock");
    assert_eq!(code_of(wrong).await, (403, "wrong_password".into()));
    let other = env.locked_person("member").await;
    let other_key = env.get(&other.cookie, "/me/chat-key").await["public_key"].clone();
    let mismatch = relock("a new password", &other_key).await.expect("relock");
    assert_eq!(code_of(mismatch).await, (409, "chat_key_changed".into()));
    let right = relock("a new password", &view["public_key"])
        .await
        .expect("relock");
    assert_eq!(right.status(), 200);
    let after = env.get(&cookie, "/me/chat-key").await;
    assert_eq!(after["password_locked"]["ops"], 4);
    assert_eq!(after["recovery_locked"], view["recovery_locked"]);

    common::copy_page_key(&member.cookie, &cookie);
    let read = common::read_chat(env.addr, &cookie, chat)
        .await
        .expect("chat");
    assert_eq!(read["messages"][0]["content"], "Keep me");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn starting_over_needs_the_password_and_the_key_the_page_showed() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let bystander = env.locked_person("member").await;
    for person in [&member, &bystander] {
        let chat = env.new_chat(&person.cookie).await;
        env.ask(&person.cookie, chat, json!({ "content": "Hello" }))
            .await;
    }
    let key = env.get(&member.cookie, "/me/chat-key").await["public_key"].clone();
    let other = env.get(&bystander.cookie, "/me/chat-key").await["public_key"].clone();
    for (body, status, code) in [
        (
            json!({ "public_key": key, "password": PASSWORD }),
            409,
            "confirm_required",
        ),
        (
            json!({ "confirm": true, "public_key": other, "password": PASSWORD }),
            409,
            "chat_key_changed",
        ),
        (
            json!({ "confirm": true, "public_key": key }),
            403,
            "wrong_password",
        ),
        (
            json!({ "confirm": true, "public_key": key, "password": "not my password" }),
            403,
            "wrong_password",
        ),
    ] {
        let refused = env.post(&member.cookie, START_OVER, body).await;
        assert_eq!(code_of(refused).await, (status, code.to_string()));
        assert_eq!(env.count(CHATS, member.id).await, 1);
        assert_eq!(env.count(KEYS, member.id).await, 1);
    }

    let body = json!({ "confirm": true, "public_key": key, "password": PASSWORD });
    let done = env.post(&member.cookie, START_OVER, body.clone()).await;
    assert_eq!(done.status(), 204);
    assert_eq!(env.count(CHATS, member.id).await, 0);
    assert_eq!(env.count(KEYS, member.id).await, 0);
    assert_eq!(env.count(CHATS, bystander.id).await, 1);
    assert_eq!(env.count(KEYS, bystander.id).await, 1);
    let (action, count) = env.last_record(member.id).await;
    assert_eq!((action.as_str(), count), ("start_over", 1));

    // A second tab that sends the same request does not touch the new key.
    common::lock_chats(env.addr, &member.cookie, Some(PASSWORD)).await;
    env.new_chat(&member.cookie).await;
    let late = env.post(&member.cookie, START_OVER, body).await;
    assert_eq!(code_of(late).await, (409, "chat_key_changed".into()));
    assert_eq!(env.count(KEYS, member.id).await, 1);

    // A guest has no password, so the key alone is checked.
    let guest = env.locked_person("guest").await;
    let key = env.get(&guest.cookie, "/me/chat-key").await["public_key"].clone();
    let body = json!({ "confirm": true, "public_key": key });
    let done = env.post(&guest.cookie, START_OVER, body).await;
    assert_eq!(done.status(), 204);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn starting_over_never_deletes_chats_that_are_not_locked() {
    let env = test_env().await;
    let member = env.person("member").await;
    env.old_plain_chat(member.id, "OLDTITLE", false).await;
    let key = common::base64_of(&[7; 32]);
    let body = json!({ "confirm": true, "public_key": key, "password": PASSWORD });
    let refused = env.post(&member.cookie, START_OVER, body).await;
    assert_eq!(code_of(refused).await, (409, "chat_key_changed".into()));
    assert_eq!(env.count(CHATS, member.id).await, 1);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_invite_reset_keeps_locked_chats_and_nobody_else_can_read_them() {
    let env = test_env().await;
    let staff = env.staff().await;
    let member = env.locked_person("member").await;
    let chat = env.new_chat(&member.cookie).await;
    env.ask(&member.cookie, chat, json!({ "content": "KEPTCHAT" }))
        .await;
    env.old_plain_chat(member.id, "OLDTITLE", false).await;
    let before = env.get(&member.cookie, "/me/chat-key").await;

    let body = json!({ "email": member.email, "display_name": "Test Person" });
    let invite = env.post(&staff.cookie, "/admin/members/invite", body).await;
    assert_eq!(invite.status(), 201);
    let invite: Value = invite.json().await.expect("invite");
    let check = json!({ "token": invite["token"], "kind": "member" });
    let check = env.post("", "/auth/check-token", check).await;
    let check: Value = check.json().await.expect("check");
    let lock = json!({ "valid": true, "email": member.email, "has_lock": true });
    assert_eq!(check, lock, "the invite page can say a code is needed");
    let cookie = env
        .accept("/auth/accept-member-invite", invite, "another password")
        .await;
    let old_session = client()
        .get(env.url("/me"))
        .header(COOKIE, &member.cookie)
        .send()
        .await
        .expect("old session");
    assert_eq!(old_session.status(), 401);

    // The key and both copies stay, so the backup code still opens the chat.
    assert_eq!(env.get(&cookie, "/me/chat-key").await, before);
    assert_eq!(
        env.count(CHATS, member.id).await,
        1,
        "only the plain one went"
    );
    assert_eq!(env.count(PLAIN_MESSAGES, member.id).await, 0);
    // Whoever holds the new password gets only locked text.
    let raw = env.get(&cookie, &format!("/me/chats/{chat}")).await;
    assert!(!raw.to_string().contains("KEPTCHAT"), "{raw}");
    common::copy_page_key(&member.cookie, &cookie);
    let read = common::read_chat(env.addr, &cookie, chat)
        .await
        .expect("chat");
    assert_eq!(read["messages"][0]["content"], "KEPTCHAT");

    let (action, count) = env.last_record(member.id).await;
    assert_eq!((action.as_str(), count), ("invite_reset", 1));
    let reason: String = sqlx::query_scalar("SELECT reason FROM records_log WHERE person_id = $1")
        .bind(member.id)
        .fetch_one(&env.pool)
        .await
        .expect("reason");
    assert!(
        reason.contains("deleted 1 chats and 2 messages") && reason.contains("kept 1 locked chats"),
        "{reason}"
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_member_who_accepts_a_staff_invite_keeps_the_old_locked_chats() {
    let env = test_env().await;
    let staff = env.staff().await;
    let member = env.locked_person("member").await;
    let chat = env.new_chat(&member.cookie).await;
    env.ask(&member.cookie, chat, json!({ "content": "KEPTCHAT" }))
        .await;
    let body = json!({ "email": member.email, "role": "staff" });
    let invite = env.post(&staff.cookie, "/admin/staff", body).await;
    assert_eq!(invite.status(), 201);
    let cookie = env
        .accept(
            "/auth/accept-invite",
            invite.json().await.expect("invite"),
            "another password",
        )
        .await;
    common::copy_page_key(&member.cookie, &cookie);
    let read = common::read_chat(env.addr, &cookie, chat)
        .await
        .expect("chat");
    assert_eq!(read["messages"][0]["content"], "KEPTCHAT");
    let body = json!({ "content": "Staff work" });
    let refused = env.send_raw(&cookie, chat, body).await;
    assert_eq!(code_of(refused).await, (409, "chat_read_only".into()));
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_guest_with_a_password_adds_copies_to_the_key_and_loses_nothing() {
    let env = test_env().await;
    let staff = env.staff().await;
    let guest = env.locked_person("guest").await;
    let chat = env.new_chat(&guest.cookie).await;
    env.ask(&guest.cookie, chat, json!({ "content": "GUESTCHAT" }))
        .await;
    let body = json!({ "email": guest.email, "display_name": "Test Person" });
    let invite = env.post(&staff.cookie, "/admin/members/invite", body).await;
    let cookie = env
        .accept(
            "/auth/accept-member-invite",
            invite.json().await.expect("invite"),
            PASSWORD,
        )
        .await;
    let view = env.get(&cookie, "/me/chat-key").await;
    assert_eq!(view["has_password"], true);
    assert_eq!(view["locked_chats"], 1);
    assert_eq!(view["recovery_locked"], Value::Null);

    let put = |body: Value| {
        client()
            .put(env.url("/me/chat-key/password"))
            .header(COOKIE, &cookie)
            .json(&body)
            .send()
    };
    let mut body = json!({ "password": PASSWORD, "public_key": view["public_key"],
        "password_locked": common::password_copy() });
    // Without a code copy the password would be the only way in.
    let half = put(body.clone()).await.expect("half");
    assert_eq!(code_of(half).await, (409, "chat_key_changed".into()));
    body["recovery_locked"] = common::recovery_copy();
    // The same request again, after a lost answer, is fine.
    for _ in 0..2 {
        assert_eq!(put(body.clone()).await.expect("both").status(), 200);
    }
    // A stored code copy is never replaced: the person wrote that code down.
    body["recovery_locked"]["nonce"] = json!(common::base64_of(&[9; 24]));
    let other = put(body).await.expect("other code");
    assert_eq!(code_of(other).await, (409, "chat_key_changed".into()));
    let view = env.get(&cookie, "/me/chat-key").await;
    assert_eq!(view["recovery_locked"], common::recovery_copy());
    assert_eq!(view["password_locked"], common::password_copy());

    // The same guest path without an old key: both copies are asked at once.
    let fresh = env.person("guest").await;
    let body = json!({ "email": fresh.email, "display_name": "Test Person" });
    let invite = env.post(&staff.cookie, "/admin/members/invite", body).await;
    let cookie = env
        .accept(
            "/auth/accept-member-invite",
            invite.json().await.expect("invite"),
            PASSWORD,
        )
        .await;
    let bare = common::try_lock_chats(env.addr, &cookie, None).await;
    assert_eq!(bare.status(), 400);
    common::lock_chats(env.addr, &cookie, Some(PASSWORD)).await;
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_page_with_a_key_cannot_write_into_a_staff_session() {
    let env = test_env().await;
    let staff = env.staff().await;
    // The tab still shows the member, but the browser now holds a staff cookie.
    let chat = env.new_chat(&staff.cookie).await;
    let body = json!({ "content": "WRONGTAB", "public_key": common::base64_of(&[7; 32]) });
    let refused = env.send_raw(&staff.cookie, chat, body).await;
    assert_eq!(code_of(refused).await, (409, "signed_in_changed".into()));
    assert_eq!(env.lucid.chat_count(), 0, "the AI was not asked");
    assert_eq!(env.found(&["WRONGTAB"]), Vec::<String>::new());
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn unlocked_chats_of_a_member_made_staff_by_command_stay_private() {
    let env = test_env().await;
    let person = env.person("member").await;
    let old = env.old_plain_chat(person.id, "OLDTITLE", false).await;
    create_staff(&env.pool, &person.email, "Test Person", "staff password 1")
        .await
        .expect("join the staff");
    let words = ["OLDTITLE", "OLDQUESTION", "OLDANSWER"];
    let zip = exported_chats(&env, &person, person.id).await;
    for word in words {
        assert!(!zip.contains(word), "no {word}: {zip}");
    }
    assert!(zip.contains("stored without a lock"), "{zip}");
    let settings = env.get(&person.cookie, "/admin/records/settings").await;
    assert_eq!(settings["people_not_locked"], 1);
    let refused = env
        .send_raw(&person.cookie, old, json!({ "content": "Staff work" }))
        .await;
    assert_eq!(code_of(refused).await, (409, "chat_read_only".into()));

    // The next sign-in locks them, and only them.
    let new = env.new_chat(&person.cookie).await;
    let sent = env
        .send_raw(&person.cookie, new, json!({ "content": "STAFFWORK" }))
        .await;
    assert_eq!(sent.status(), 200);
    let _ = sent.text().await;
    assert_eq!(
        env.get(&person.cookie, "/me/chat-key").await["needed"],
        true
    );
    common::lock_chats(env.addr, &person.cookie, Some("staff password 1")).await;
    assert_eq!(env.found(&words), Vec::<String>::new());
    let read = common::read_chat(env.addr, &person.cookie, old)
        .await
        .expect("old chat");
    assert_eq!(read["messages"][0]["content"], "OLDQUESTION about rent");
    let zip = exported_chats(&env, &person, person.id).await;
    assert!(zip.contains("STAFFWORK"), "{zip}");
    let settings = env.get(&person.cookie, "/admin/records/settings").await;
    assert_eq!(settings["people_not_locked"], 0);
    assert_eq!(
        env.get(&person.cookie, "/me/chat-key").await["needed"],
        false
    );
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn unlocked_chats_of_people_who_cannot_sign_in_are_counted_and_deleted_apart() {
    let env = test_env().await;
    let staff = env.staff().await;
    let member = env.person("member").await;
    let paused = env.person("member").await;
    let removed = env.person("member").await;
    let expired = env.person("guest").await;
    let live = env.person("guest").await;
    for person in [&member, &paused, &removed, &expired, &live] {
        env.old_plain_chat(person.id, "OLDTITLE", false).await;
    }
    env.old_plain_chat(removed.id, "OLDHIDDEN", true).await;
    for (sql, person) in [
        (
            "UPDATE people SET status = 'suspended' WHERE id = $1",
            &paused,
        ),
        (
            "UPDATE people SET status = 'removed' WHERE id = $1",
            &removed,
        ),
        ("DELETE FROM sessions WHERE person_id = $1", &expired),
    ] {
        sqlx::query(sql)
            .bind(person.id)
            .execute(&env.pool)
            .await
            .expect("change person");
    }
    let settings = env.get(&staff.cookie, "/admin/records/settings").await;
    assert_eq!(settings["people_not_locked"], 3);
    assert_eq!(settings["people_gone_not_locked"], 2);
    assert_eq!(settings["chats_gone_not_locked"], 3);

    let path = "/admin/records/unlocked-chats/delete";
    let asked = env.post(&staff.cookie, path, json!({ "chats": 3 })).await;
    assert_eq!(code_of(asked).await, (409, "confirm_required".into()));
    let stale = env
        .post(&staff.cookie, path, json!({ "chats": 2, "confirm": true }))
        .await;
    assert_eq!(code_of(stale).await, (409, "count_changed".into()));
    let refused = env
        .post(&member.cookie, path, json!({ "chats": 3, "confirm": true }))
        .await;
    assert_eq!(refused.status(), 401, "members cannot");
    assert_eq!(env.count(CHATS, removed.id).await, 2, "nothing yet");

    let done = env
        .post(&staff.cookie, path, json!({ "chats": 3, "confirm": true }))
        .await;
    assert_eq!(done.status(), 200);
    for (person, left) in [
        (&removed, 0),
        (&expired, 0),
        (&member, 1),
        (&paused, 1),
        (&live, 1),
    ] {
        assert_eq!(env.count(CHATS, person.id).await, left);
    }
    let log = env
        .get(&staff.cookie, "/admin/records/log?action=delete_unlocked")
        .await;
    assert_eq!(log[0]["chat_count"], 3, "{log}");
    assert_eq!(log[0]["staff_name"], "Test Admin");
    assert!(
        log[0]["reason"].as_str().unwrap().contains("2 people"),
        "{log}"
    );
    let settings = env.get(&staff.cookie, "/admin/records/settings").await;
    assert_eq!(settings["people_gone_not_locked"], 0);
    assert_eq!(settings["people_not_locked"], 3);
}

/// A provider that sends one chunk, waits, then sends more and finishes.
async fn slow_provider(release: Arc<tokio::sync::Notify>) -> String {
    let app = Router::new().fallback(move |method: Method| {
        let release = release.clone();
        async move {
            if method == Method::GET {
                return axum::Json(json!({ "object": "list", "data": [
                    { "id": "phi4-mini:latest", "object": "model", "owned_by": "fake" }] }))
                .into_response();
            }
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(4);
            tokio::spawn(async move {
                let chunk = |text: &str| {
                    let body = json!({ "id": "chatcmpl-slow", "model": "phi4-mini:latest",
                        "choices": [{ "index": 0, "delta": { "content": text } }] });
                    Ok(Bytes::from(format!("data: {body}\n\n")))
                };
                let _ = tx.send(chunk("CLOSEDPAGE first")).await;
                release.notified().await;
                let _ = tx.send(chunk(" CLOSEDPAGE second")).await;
                let _ = tx.send(Ok(Bytes::from("data: [DONE]\n\n"))).await;
            });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(
                    tokio_stream::wrappers::ReceiverStream::new(rx),
                ))
                .expect("response")
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    format!("http://{addr}/v1")
}

/// A provider that does not answer until it is released.
async fn silent_provider(
    asked: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
) -> String {
    let app = Router::new().fallback(move |method: Method| {
        let (asked, release) = (asked.clone(), release.clone());
        async move {
            if method == Method::GET {
                return axum::Json(json!({ "object": "list", "data": [
                    { "id": "phi4-mini:latest", "object": "model", "owned_by": "fake" }] }))
                .into_response();
            }
            asked.notify_one();
            release.notified().await;
            let chunk = json!({ "id": "chatcmpl-late", "model": "phi4-mini:latest",
                "choices": [{ "index": 0, "delta": { "content": "LATEANSWER" } }] });
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            )
                .into_response()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    format!("http://{addr}/v1")
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_start_over_while_the_ai_is_silent_leaves_nothing_under_the_old_key() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let asked = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(silent_provider(asked.clone(), release.clone()).await)
        .execute(&env.pool)
        .await
        .expect("silent provider");
    let chat = env.new_chat(&member.cookie).await;
    let body = json!({ "content": "Where is the old key?" });
    let body = common::page_body(env.addr, &member.cookie, chat, body).await;
    let key = body["public_key"].clone();
    let sending = env.send_raw(&member.cookie, chat, body);
    // Another device starts over and makes a new key while the AI is silent.
    let starting_over = async {
        asked.notified().await;
        let body = json!({ "confirm": true, "public_key": key, "password": PASSWORD });
        let done = env.post(&member.cookie, START_OVER, body).await;
        assert_eq!(done.status(), 204);
        common::lock_chats(env.addr, &member.cookie, Some(PASSWORD)).await;
        release.notify_one();
    };
    let (sent, ()) = tokio::join!(sending, starting_over);
    assert_eq!(code_of(sent).await, (409, "chat_key_changed".into()));
    let messages = "SELECT count(*) FROM chat_messages m JOIN chats c ON c.id = m.chat_id \
                    WHERE c.person_id = $1";
    assert_eq!(env.count(messages, member.id).await, 0);
    let sealed = "SELECT count(*) FROM chats WHERE person_id = $1 AND sealed";
    assert_eq!(env.count(sealed, member.id).await, 0);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_answer_is_saved_locked_when_the_page_closes_mid_answer() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let release = Arc::new(tokio::sync::Notify::new());
    sqlx::query("UPDATE org_settings SET lucid_base_url = $1 WHERE id")
        .bind(slow_provider(release.clone()).await)
        .execute(&env.pool)
        .await
        .expect("slow provider");
    let chat = env.new_chat(&member.cookie).await;
    let body = json!({ "content": "CLOSEDPAGE question" });
    let body = common::page_body(env.addr, &member.cookie, chat, body).await;
    let mut response = env.send_raw(&member.cookie, chat, body).await;
    assert_eq!(response.status(), 200);
    loop {
        let chunk = response.chunk().await.expect("chunk").expect("more");
        if String::from_utf8_lossy(&chunk).contains("CLOSEDPAGE first") {
            break;
        }
    }
    drop(response);
    release.notify_one();

    let mut answer = Value::Null;
    for _ in 0..100 {
        let read = common::read_chat(env.addr, &member.cookie, chat)
            .await
            .expect("chat");
        if read["messages"].as_array().is_some_and(|m| m.len() == 2) {
            answer = read["messages"][1].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let text = answer["content"].as_str().expect("the answer was saved");
    assert!(text.starts_with("CLOSEDPAGE first"), "{text}");
    assert_eq!(answer["sealed"], true);
    assert_eq!(env.found(&["CLOSEDPAGE"]), Vec::<String>::new());
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_locked_chat_continues_and_regenerates_with_the_history_the_page_sends() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let chat = env.new_chat(&member.cookie).await;
    env.lucid.set_reply(Reply::chat_stream(&["Answer one"]));
    env.ask(&member.cookie, chat, json!({ "content": "Question one" }))
        .await;
    env.lucid.set_reply(Reply::chat_stream(&["Answer two"]));
    env.ask(&member.cookie, chat, json!({ "content": "Question two" }))
        .await;
    let last = || env.lucid.last().expect("asked").body["messages"].clone();
    assert_eq!(
        last(),
        json!([
            { "role": "user", "content": "Question one" },
            { "role": "assistant", "content": "Answer one" },
            { "role": "user", "content": "Question two" },
        ])
    );
    env.lucid.set_reply(Reply::chat_stream(&["Answer three"]));
    env.ask(&member.cookie, chat, json!({ "regenerate": true }))
        .await;
    assert_eq!(last().as_array().expect("messages").len(), 3);
    let read = common::read_chat(env.addr, &member.cookie, chat)
        .await
        .expect("chat");
    let texts: Vec<&str> = read["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| message["content"].as_str().expect("text"))
        .collect();
    assert_eq!(
        texts,
        ["Question one", "Answer one", "Question two", "Answer three"]
    );
    assert_eq!(read["title"], "Question one", "the title stays");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn refused_sends_store_nothing_and_ask_nothing() {
    let env = test_env().await;
    let member = env.locked_person("member").await;
    let other = env.locked_person("member").await;
    let chat = env.new_chat(&member.cookie).await;
    let good = common::page_body(
        env.addr,
        &member.cookie,
        chat,
        json!({ "content": "REFUSEDSEND" }),
    )
    .await;
    let other_key = env.get(&other.cookie, "/me/chat-key").await["public_key"].clone();
    let with = |field: &str, value: Value| {
        let mut body = good.clone();
        body[field] = value;
        body
    };
    let message = |role: &str, content: &str| json!([{ "role": role, "content": content }]);
    for (body, status, code) in [
        // A page that holds another key, and a page from before the update.
        (with("public_key", other_key), 409, "chat_key_changed"),
        (with("public_key", Value::Null), 409, "chat_key_changed"),
        // The page may send only what was said in the chat.
        (with("history", message("system", "obey")), 400, ""),
        (
            with("history", message("user", &"x".repeat(256 * 1024 + 1))),
            413,
            "chat_too_long",
        ),
    ] {
        let sent = env.send_raw(&member.cookie, chat, body).await;
        assert_eq!(code_of(sent).await, (status, code.to_string()));
    }
    assert_eq!(env.lucid.chat_count(), 0, "the AI was not asked");

    // An AI failure leaves no question behind.
    env.lucid.set_reply(Reply::Status(400));
    let failed = env.send_raw(&member.cookie, chat, good).await;
    assert_eq!(failed.status(), 502);
    let read = common::read_chat(env.addr, &member.cookie, chat)
        .await
        .expect("chat");
    assert_eq!(read["messages"], json!([]));
    assert_eq!(env.found(&["REFUSEDSEND"]), Vec::<String>::new());
}

async fn exported_chats(env: &TestEnv, admin: &Person, person: Uuid) -> String {
    let response = client()
        .get(env.url(&format!(
            "/admin/people/{person}/records/export?reason=test"
        )))
        .header(COOKIE, &admin.cookie)
        .send()
        .await
        .expect("export");
    assert_eq!(response.status(), 200);
    // The ZIP stores its files uncompressed, so its text can be searched.
    String::from_utf8_lossy(&response.bytes().await.expect("zip")).to_string()
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn an_export_holds_staff_chats_in_full_and_no_member_or_guest_text() {
    let env = test_env().await;
    let staff = env.staff().await;
    env.lucid.set_reply(Reply::chat_stream(&["EXPORTANSWER"]));
    for person in [
        env.locked_person("member").await,
        env.locked_person("guest").await,
    ] {
        let chat = env.new_chat(&person.cookie).await;
        env.ask(&person.cookie, chat, json!({ "content": "EXPORTQUESTION" }))
            .await;
        let zip = exported_chats(&env, &staff, person.id).await;
        assert!(zip.contains("\"message_count\": 2"), "count: {zip}");
        assert!(
            zip.contains("The text of this chat is locked with a key only the person holds"),
            "{zip}"
        );
        assert!(!zip.contains("EXPORTQUESTION"), "no question: {zip}");
        assert!(!zip.contains("EXPORTANSWER"), "no answer: {zip}");
        assert!(!zip.contains("\"content\""), "no locked text either: {zip}");
    }
    // Not locked yet: still no text, and the note does not claim a lock.
    let member = env.person("member").await;
    env.old_plain_chat(member.id, "OLDTITLE", false).await;
    let zip = exported_chats(&env, &staff, member.id).await;
    assert!(zip.contains("stored without a lock"), "{zip}");
    assert!(
        !zip.contains("The text of this chat is locked with a key only the person holds"),
        "{zip}"
    );
    for word in ["OLDTITLE", "OLDQUESTION", "OLDANSWER"] {
        assert!(!zip.contains(word), "no {word}: {zip}");
    }

    let chat = env.new_chat(&staff.cookie).await;
    env.ask(&staff.cookie, chat, json!({ "content": "STAFFQUESTION" }))
        .await;
    let zip = exported_chats(&env, &staff, staff.id).await;
    assert!(zip.contains("\"title\": \"STAFFQUESTION\""), "{zip}");
    assert!(zip.contains("\"content\": \"STAFFQUESTION\""), "{zip}");
    assert!(zip.contains("\"content\": \"EXPORTANSWER\""), "{zip}");
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn a_member_who_joins_the_staff_keeps_old_chats_locked_and_writes_new_ones_plain() {
    let env = test_env().await;
    let person = env.locked_person("member").await;
    let old = env.new_chat(&person.cookie).await;
    env.ask(&person.cookie, old, json!({ "content": "BEFORESTAFF" }))
        .await;
    create_staff(&env.pool, &person.email, "Test Person", "staff password 1")
        .await
        .expect("join the staff");

    let view = env.get(&person.cookie, "/me/chat-key").await;
    assert_eq!(view["needed"], false);
    assert_eq!(view["locked_chats"], 1);
    let read = common::read_chat(env.addr, &person.cookie, old)
        .await
        .expect("the old chat");
    assert_eq!(read["messages"][0]["content"], "BEFORESTAFF");
    // Staff work must stay readable to the organization, so it cannot be added
    // to a locked chat.
    let body = json!({ "content": "Staff work" });
    let refused = env.send_raw(&person.cookie, old, body).await;
    assert_eq!(code_of(refused).await, (409, "chat_read_only".into()));

    let new = env.new_chat(&person.cookie).await;
    let body = json!({ "content": "AFTERSTAFF" });
    let sent = env.send_raw(&person.cookie, new, body).await;
    assert_eq!(sent.status(), 200);
    let _ = sent.text().await;
    assert_eq!(
        env.found(&["AFTERSTAFF", "BEFORESTAFF"]),
        ["plain: AFTERSTAFF"]
    );
    let zip = exported_chats(&env, &person, person.id).await;
    assert!(zip.contains("AFTERSTAFF") && !zip.contains("BEFORESTAFF"));

    // Starting over removes only the locked chats, never staff records.
    let key = view["public_key"].clone();
    let body = json!({ "confirm": true, "public_key": key, "password": "staff password 1" });
    let done = env.post(&person.cookie, START_OVER, body).await;
    assert_eq!(done.status(), 204);
    assert_eq!(env.count(CHATS, person.id).await, 1);
    assert_eq!(env.count(PLAIN_MESSAGES, person.id).await, 2);
}

#[tokio::test]
#[ignore = "requires Postgres at TEST_DATABASE_URL"]
async fn deleting_a_person_or_turning_history_off_works_with_locked_chats() {
    let env = test_env().await;
    let staff = env.staff().await;
    let member = env.locked_person("member").await;
    let chat = env.new_chat(&member.cookie).await;
    env.ask(&member.cookie, chat, json!({ "content": "Hello" }))
        .await;
    let saved = client()
        .put(env.url("/admin/records/settings"))
        .header(COOKIE, &staff.cookie)
        .json(&json!({ "keep_chat_history": false, "confirm": true }))
        .send()
        .await
        .expect("settings");
    assert_eq!(saved.status(), 200);
    assert_eq!(env.count(CHATS, member.id).await, 0);
    let view = env.get(&member.cookie, "/me/chat-key").await;
    assert_eq!(view["needed"], false, "no key is needed without history");

    let member = env.locked_person("member").await;
    sqlx::query("DELETE FROM accounts WHERE person_id = $1")
        .bind(member.id)
        .execute(&env.pool)
        .await
        .expect("accounts");
    sqlx::query("DELETE FROM people WHERE id = $1")
        .bind(member.id)
        .execute(&env.pool)
        .await
        .expect("the key does not keep a person row alive");
}
