-- Locked chat history.
--
-- The saved chats of members and guests are locked with a key only that person
-- holds. The hub keeps the public key and can only add to a locked chat; the
-- private key is stored here only in locked form, once under the person's
-- password and once under their backup code. A guest has neither copy: the
-- guest's private key never leaves the guest's browser.
--
-- Staff chats stay as they were, so an organization can answer a records
-- request about its own work.

-- True when `title` is a sealed box (base64) and every message in the chat is
-- locked too. The default title 'New chat' holds no text and stays plain until
-- the first question names the chat.
ALTER TABLE chats
    ADD COLUMN sealed boolean NOT NULL DEFAULT false;

-- True when `content` is a sealed box (base64) and `sources`, when present, is
-- a JSON string holding a sealed box.
ALTER TABLE chat_messages
    ADD COLUMN sealed boolean NOT NULL DEFAULT false;

-- True for a chat a member or guest wrote before joining the staff. It stays
-- private: it is not exported as a staff chat and cannot be continued.
ALTER TABLE chats
    ADD COLUMN before_staff boolean NOT NULL DEFAULT false;

-- Two more lines in the records log: a person who started over deleted their
-- own locked chats, and an administrator deleted unlocked chats of people who
-- can no longer sign in.
ALTER TABLE records_log DROP CONSTRAINT IF EXISTS records_log_action_check;
ALTER TABLE records_log ADD CONSTRAINT records_log_action_check
    CHECK (action IN ('retention_delete', 'export', 'delete_on_request', 'invite_reset',
                      'start_over', 'delete_unlocked'));

CREATE TABLE chat_keys (
    person_id       uuid PRIMARY KEY REFERENCES people(id) ON DELETE CASCADE,
    public_key      bytea NOT NULL CHECK (octet_length(public_key) = 32),
    -- The private key locked with a key made from the password, with the salt
    -- and the settings needed to make that key again. NULL for a guest.
    password_locked jsonb,
    -- The private key locked with the backup code. NULL for a guest.
    recovery_locked jsonb,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);

-- The default member notice said that staff may export a person's chats. That
-- is no longer true for members and guests. Only the built-in default changes;
-- an organization's edited text is left alone (matched exactly against the old
-- default before replacing).
ALTER TABLE org_settings
    ALTER COLUMN member_notice_md_en SET DEFAULT $notice_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Your saved chats are locked with a key only you hold. Staff cannot read them, export them or get them from a backup made after they were locked. While the AI answers, the organization's computer reads your question. Staff can see usage counts, and how many chats you have and when. They may delete a person's chats to answer a legal request. Every export and deletion is written in a records log.
- **Your backup code:** if you forget your password, only your backup code opens your old chats. Without your password and without the code, your old chats are gone forever. No exceptions: staff cannot get them back, nobody can. A guest has no backup code: a guest's chats are gone forever when the guest signs out, clears the browser, or when the guest's sign-in ends after 8 hours.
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
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. Tus chats guardados están bloqueados con una clave que solo tienes tú. El personal no puede leerlos, exportarlos ni sacarlos de una copia de seguridad hecha después de bloquearlos. Mientras la IA responde, la computadora de la organización lee tu pregunta. El personal puede ver los conteos de uso, y cuántos chats tienes y de qué fechas. Puede borrar los chats de una persona para responder a una solicitud legal. Cada exportación y cada borrado se anota en un registro.
- **Tu código de respaldo:** si olvidas tu contraseña, solo tu código de respaldo abre tus chats anteriores. Sin tu contraseña y sin el código, tus chats anteriores se pierden para siempre. Sin excepciones: el personal no puede recuperarlos, nadie puede. Un invitado no tiene código de respaldo: sus chats se pierden para siempre cuando cierra la sesión, borra los datos del navegador o cuando su sesión termina después de 8 horas.
- **Cuánto tiempo:** guardamos los chats durante el número de días que fija esta organización, o hasta que borres un chat. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$notice_es$;

UPDATE org_settings
SET member_notice_md_en = $new_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Your saved chats are locked with a key only you hold. Staff cannot read them, export them or get them from a backup made after they were locked. While the AI answers, the organization's computer reads your question. Staff can see usage counts, and how many chats you have and when. They may delete a person's chats to answer a legal request. Every export and deletion is written in a records log.
- **Your backup code:** if you forget your password, only your backup code opens your old chats. Without your password and without the code, your old chats are gone forever. No exceptions: staff cannot get them back, nobody can. A guest has no backup code: a guest's chats are gone forever when the guest signs out, clears the browser, or when the guest's sign-in ends after 8 hours.
- **How long:** chats are kept for the number of days this organization sets, or until you delete a chat. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$new_en$
WHERE member_notice_md_en = $old_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts. They do not browse your chats, but they may export or delete a person's chats to answer a legal request, such as a public-records request. Every export and deletion is written in a records log.
- **How long:** chats are kept for the number of days this organization sets, or until you delete a chat. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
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
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. Tus chats guardados están bloqueados con una clave que solo tienes tú. El personal no puede leerlos, exportarlos ni sacarlos de una copia de seguridad hecha después de bloquearlos. Mientras la IA responde, la computadora de la organización lee tu pregunta. El personal puede ver los conteos de uso, y cuántos chats tienes y de qué fechas. Puede borrar los chats de una persona para responder a una solicitud legal. Cada exportación y cada borrado se anota en un registro.
- **Tu código de respaldo:** si olvidas tu contraseña, solo tu código de respaldo abre tus chats anteriores. Sin tu contraseña y sin el código, tus chats anteriores se pierden para siempre. Sin excepciones: el personal no puede recuperarlos, nadie puede. Un invitado no tiene código de respaldo: sus chats se pierden para siempre cuando cierra la sesión, borra los datos del navegador o cuando su sesión termina después de 8 horas.
- **Cuánto tiempo:** guardamos los chats durante el número de días que fija esta organización, o hasta que borres un chat. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$new_es$
WHERE member_notice_md_es = $old_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso. No revisa tus chats, pero puede exportarlos o borrar los chats de una persona para responder a una solicitud legal, como una solicitud de registros públicos. Cada exportación y cada borrado se anota en un registro.
- **Cuánto tiempo:** guardamos los chats durante el número de días que fija esta organización, o hasta que borres un chat. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$old_es$;
