-- Member extras: a privacy notice every member and guest accepts once, and
-- staff follow-up on invites that were sent but not accepted yet.
--
-- The notice is a template the organization edits on the Settings page. The
-- version is bumped on every save, so a changed notice is shown again at the
-- next sign-in. English and Spanish are stored side by side.

ALTER TABLE org_settings
    ADD COLUMN member_notice_md_en text NOT NULL DEFAULT $notice_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts, but they do not read your chats.
- **How long:** we keep chats for as long as the retention setting says, or until you delete a chat. Usage counts are kept for the organization's records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$notice_en$,
    ADD COLUMN member_notice_md_es text NOT NULL DEFAULT $notice_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso, pero no lee tus chats.
- **Cuánto tiempo:** guardamos los chats durante el tiempo que indique la configuración de conservación, o hasta que borres un chat. Los conteos de uso se guardan para los registros de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$notice_es$,
    ADD COLUMN member_notice_version int NOT NULL DEFAULT 1
        CHECK (member_notice_version > 0);

-- The version of the notice a person accepted, and when. Null until they
-- accept the current version for the first time.
ALTER TABLE people
    ADD COLUMN notice_accepted_version int,
    ADD COLUMN notice_accepted_at timestamptz;

-- Follow-up on sent invites: was it emailed, and did staff cancel it?
ALTER TABLE member_invites
    ADD COLUMN emailed_at timestamptz,
    ADD COLUMN cancelled_at timestamptz;

CREATE INDEX member_invites_pending_idx
    ON member_invites (created_at DESC)
    WHERE used_at IS NULL AND cancelled_at IS NULL;
