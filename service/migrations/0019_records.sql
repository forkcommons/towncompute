-- Records rules: retention, export and deletion on request.
--
-- Every export and deletion is written to `records_log` with who did it, whose
-- records they were, why, and how many chats were affected. The log is
-- read-only and has no delete route.

CREATE TABLE records_log (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    action     text NOT NULL
        CHECK (action IN ('retention_delete', 'export', 'delete_on_request')),
    person_id  uuid REFERENCES people(id) ON DELETE SET NULL,
    -- Names are kept as written at the time, so a later removal or rename does
    -- not erase who the line is about.
    person_name text,
    staff_id   uuid REFERENCES people(id) ON DELETE SET NULL,
    staff_name text,
    -- Free text: the request number or other reason staff typed.
    reason     text,
    chat_count int NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX records_log_created_idx ON records_log (created_at DESC);
CREATE INDEX records_log_action_created_idx ON records_log (action, created_at DESC);

-- The default member notice now describes the records rules: retention,
-- staff export or deletion for a legal request, and usage counts kept for
-- billing. Only the built-in default changes; an organization's edited text is
-- left alone (matched exactly against the old default before replacing).
ALTER TABLE org_settings
    ALTER COLUMN member_notice_md_en SET DEFAULT $notice_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts. They do not browse your chats, but they may export or delete a person's chats to answer a legal request, such as a public-records request. Every export and deletion is written in a records log.
- **How long:** chats are kept for the number of days this organization sets, or until you delete a chat. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$notice_en$,
    ALTER COLUMN member_notice_md_es SET DEFAULT $notice_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso. No revisa tus chats, pero puede exportarlos o borrar los chats de una persona para responder a una solicitud legal, como una solicitud de registros públicos. Cada exportación y cada borrado se anota en un registro.
- **Cuánto tiempo:** guardamos los chats durante el número de días que fija esta organización, o hasta que borres un chat. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$notice_es$;

-- Existing organizations that never edited the notice still hold the old
-- default text in the column. Replace it only when it is exactly the old
-- default; edited text is not touched.
UPDATE org_settings
SET member_notice_md_en = $new_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts. They do not browse your chats, but they may export or delete a person's chats to answer a legal request, such as a public-records request. Every export and deletion is written in a records log.
- **How long:** chats are kept for the number of days this organization sets, or until you delete a chat. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$new_en$
WHERE member_notice_md_en = $old_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts, but they do not read your chats.
- **How long:** we keep chats for as long as the retention setting says, or until you delete a chat. Usage counts are kept for the organization's records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$old_en$;

UPDATE org_settings
SET member_notice_md_es = $new_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso. No revisa tus chats, pero puede exportarlos o borrar los chats de una persona para responder a una solicitud legal, como una solicitud de registros públicos. Cada exportación y cada borrado se anota en un registro.
- **Cuánto tiempo:** guardamos los chats durante el número de días que fija esta organización, o hasta que borres un chat. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$new_es$
WHERE member_notice_md_es = $old_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso, pero no lee tus chats.
- **Cuánto tiempo:** guardamos los chats durante el tiempo que indique la configuración de conservación, o hasta que borres un chat. Los conteos de uso se guardan para los registros de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$old_es$;
