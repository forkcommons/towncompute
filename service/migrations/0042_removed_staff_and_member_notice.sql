-- A removed staff member is kept, with their chats and receipts, like a removed
-- member. Their address is moved aside so it can be used again.
ALTER TABLE people ADD COLUMN former_email text;

ALTER TABLE records_log DROP CONSTRAINT IF EXISTS records_log_action_check;
ALTER TABLE records_log ADD CONSTRAINT records_log_action_check
    CHECK (action IN ('retention_delete', 'export', 'delete_on_request', 'invite_reset',
                      'start_over', 'delete_unlocked', 'staff_removed',
                      'member_removed'));

-- half-way guests: begin
-- Before this version a guest who accepted an invite kept part of the guest
-- state: a staff invite left the account a guest account, a member invite left
-- the person a guest. Give them what accepting gives now. Guests who only used
-- a guest code have no password and stay as they are. Status is not touched.
WITH halfway AS (
    SELECT p.id, CASE WHEN p.role = 'staff' THEN 'staff' ELSE 'member' END AS kind
    FROM people p
    WHERE (p.role = 'staff' AND EXISTS (
              SELECT 1 FROM accounts a WHERE a.person_id = p.id AND a.kind = 'guest'))
       OR (p.role = 'guest' AND EXISTS (
              SELECT 1 FROM member_credentials c WHERE c.person_id = p.id))
), account_kind AS (
    UPDATE accounts a SET kind = h.kind FROM halfway h
    WHERE a.person_id = h.id AND a.kind = 'guest'
), person_role AS (
    UPDATE people p SET role = h.kind FROM halfway h
    WHERE p.id = h.id AND p.role = 'guest'
), ended AS (
    UPDATE guests g SET expired_at = now() FROM halfway h
    WHERE g.guest_person_id = h.id AND g.expired_at IS NULL
    RETURNING g.id, h.kind
)
INSERT INTO guest_ledger (guest_id, event, detail)
SELECT id, 'expired', 'given a ' || kind || ' account' FROM ended;
-- half-way guests: end

-- People removed before this version still hold their address and may still
-- have a password, a session or a key. Treat them like a removal made now:
-- open links to the address close (unless somebody else uses it today), every
-- way in ends, and the address moves aside. Chats and receipts stay.
UPDATE member_invites SET cancelled_at = now()
WHERE used_at IS NULL AND cancelled_at IS NULL
  AND lower(email) IN (SELECT lower(email) FROM people
                       WHERE status = 'removed' AND email IS NOT NULL)
  AND lower(email) NOT IN (SELECT lower(email) FROM people
                           WHERE status <> 'removed' AND email IS NOT NULL);
UPDATE staff_invites SET expires_at = 'epoch'
WHERE used_at IS NULL
  AND lower(email) IN (SELECT lower(email) FROM people
                       WHERE status = 'removed' AND email IS NOT NULL)
  AND lower(email) NOT IN (SELECT lower(email) FROM people
                           WHERE status <> 'removed' AND email IS NOT NULL);
DELETE FROM sessions WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM member_credentials WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM staff_credentials WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM staff_two_step WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM staff_recovery_codes WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM login_challenges WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM password_resets WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
DELETE FROM tool_api_keys WHERE person_id IN (SELECT id FROM people WHERE status = 'removed');
UPDATE encrypted_keys SET revoked_at = now()
WHERE revoked_at IS NULL AND account_id IN (
    SELECT a.id FROM accounts a JOIN people p ON p.id = a.person_id WHERE p.status = 'removed');
UPDATE people SET former_email = email, email = NULL
WHERE status = 'removed' AND email IS NOT NULL;

-- The default member notice now says where a question can go. Only the built-in
-- default changes (matched exactly); an edited text is left alone. A changed
-- notice gets a new version, so members see it once more.
ALTER TABLE org_settings
    ALTER COLUMN member_notice_md_en SET DEFAULT $new_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Your saved chats are locked with a key only you hold. Staff cannot read them, export them or get them from a backup made after they were locked. While the AI answers, the computer that answers reads your question. Staff can see usage counts, and how many chats you have and when. They may delete a person's chats to answer a legal request. Every export and deletion that staff make is written in a records log.
- **Your backup code:** if you forget your password, only your backup code opens your old chats. Without your password and without the code, your old chats are gone forever. No exceptions: staff cannot get them back, nobody can. A guest has no backup code: a guest's chats are gone forever when the guest signs out, clears the browser, or when the guest's sign-in ends after 8 hours.
- **How long:** if this organization sets a number of days, a chat with no new question for that many days is deleted. You can also delete a chat yourself. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **Where your question goes:** your question is answered on this organization's computers: its main computer and, if the organization has added them, helper computers. A helper computer that works on your question can read it. If staff have set up an extra AI server (Strata) on another computer, your question can also go to that computer, and it can read it. If staff have joined another organization's group, your question may also be answered on that organization's computers, and that organization can read it.
- **Web search:** if web search is set up here, the main computer may search the web before the AI answers. It decides this by itself; you are not asked. It sends a few search words or a short part of your question to outside search sites, and it opens some of the pages they list. The words come from your question and sometimes from earlier messages in the chat. Your name is not added, but a name you type can end up in the search words. Those sites see the organization's internet address.
- **Backup AI service:** if staff turn one on and the organization's computers cannot answer, your question goes to that service, together with the earlier messages of the chat and any web text found for it. The line under the answer names the service.
- **Local-only mode:** if this organization turns it on, there is no web search, no backup service, no helper computer, no AI server on another computer and no computer of another organization. Your question stays on the organization's main computer.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$new_en$,
    ALTER COLUMN member_notice_md_es SET DEFAULT $new_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. Tus chats guardados están bloqueados con una clave que solo tienes tú. El personal no puede leerlos, exportarlos ni sacarlos de una copia de seguridad hecha después de bloquearlos. Mientras la IA responde, la computadora que responde lee tu pregunta. El personal puede ver los conteos de uso, y cuántos chats tienes y de qué fechas. Puede borrar los chats de una persona para responder a una solicitud legal. Cada exportación y cada borrado que hace el personal se anota en un registro.
- **Tu código de respaldo:** si olvidas tu contraseña, solo tu código de respaldo abre tus chats anteriores. Sin tu contraseña y sin el código, tus chats anteriores se pierden para siempre. Sin excepciones: el personal no puede recuperarlos, nadie puede. Un invitado no tiene código de respaldo: sus chats se pierden para siempre cuando cierra la sesión, borra los datos del navegador o cuando su sesión termina después de 8 horas.
- **Cuánto tiempo:** si esta organización fija un número de días, un chat sin ninguna pregunta nueva durante esos días se borra. También puedes borrar un chat cuando quieras. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **A dónde va tu pregunta:** tu pregunta se responde en las computadoras de esta organización: su computadora principal y, si la organización las ha añadido, computadoras ayudantes. Una computadora ayudante que trabaja en tu pregunta puede leerla. Si el personal ha configurado un servidor de IA adicional (Strata) en otra computadora, tu pregunta también puede ir a esa computadora, y esa computadora puede leerla. Si el personal se ha unido al grupo de otra organización, tu pregunta también puede responderse en las computadoras de esa organización, y esa organización puede leerla.
- **Búsqueda en internet:** si aquí está configurada, la computadora principal puede buscar en internet antes de que responda la IA. Lo decide sola; no se te pregunta. Envía unas pocas palabras de búsqueda o una parte corta de tu pregunta a sitios de búsqueda externos, y abre algunas de las páginas que estos muestran. Las palabras salen de tu pregunta y a veces de mensajes anteriores del chat. No se añade tu nombre, pero un nombre que escribas puede acabar entre las palabras de búsqueda. Esos sitios ven la dirección de internet de la organización.
- **Servicio de IA de respaldo:** si el personal activa uno y las computadoras de la organización no pueden responder, tu pregunta se envía a ese servicio, junto con los mensajes anteriores del chat y el texto de internet que se haya encontrado. La línea bajo la respuesta dice qué servicio fue.
- **Modo Solo local:** si esta organización lo activa, no hay búsqueda en internet, ni servicio de respaldo, ni computadoras ayudantes, ni un servidor de IA en otra computadora ni computadoras de otra organización. Tu pregunta se queda en la computadora principal de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$new_es$;

-- An unedited default is replaced, and members see it once more. Every earlier
-- default counts: a text that was only saved did not change with later ones. If
-- staff changed either language, neither is touched, so the two never differ in
-- what they say.
UPDATE org_settings
SET member_notice_md_en = $new_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Your saved chats are locked with a key only you hold. Staff cannot read them, export them or get them from a backup made after they were locked. While the AI answers, the computer that answers reads your question. Staff can see usage counts, and how many chats you have and when. They may delete a person's chats to answer a legal request. Every export and deletion that staff make is written in a records log.
- **Your backup code:** if you forget your password, only your backup code opens your old chats. Without your password and without the code, your old chats are gone forever. No exceptions: staff cannot get them back, nobody can. A guest has no backup code: a guest's chats are gone forever when the guest signs out, clears the browser, or when the guest's sign-in ends after 8 hours.
- **How long:** if this organization sets a number of days, a chat with no new question for that many days is deleted. You can also delete a chat yourself. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **Where your question goes:** your question is answered on this organization's computers: its main computer and, if the organization has added them, helper computers. A helper computer that works on your question can read it. If staff have set up an extra AI server (Strata) on another computer, your question can also go to that computer, and it can read it. If staff have joined another organization's group, your question may also be answered on that organization's computers, and that organization can read it.
- **Web search:** if web search is set up here, the main computer may search the web before the AI answers. It decides this by itself; you are not asked. It sends a few search words or a short part of your question to outside search sites, and it opens some of the pages they list. The words come from your question and sometimes from earlier messages in the chat. Your name is not added, but a name you type can end up in the search words. Those sites see the organization's internet address.
- **Backup AI service:** if staff turn one on and the organization's computers cannot answer, your question goes to that service, together with the earlier messages of the chat and any web text found for it. The line under the answer names the service.
- **Local-only mode:** if this organization turns it on, there is no web search, no backup service, no helper computer, no AI server on another computer and no computer of another organization. Your question stays on the organization's main computer.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$new_en$,
    member_notice_md_es = $new_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. Tus chats guardados están bloqueados con una clave que solo tienes tú. El personal no puede leerlos, exportarlos ni sacarlos de una copia de seguridad hecha después de bloquearlos. Mientras la IA responde, la computadora que responde lee tu pregunta. El personal puede ver los conteos de uso, y cuántos chats tienes y de qué fechas. Puede borrar los chats de una persona para responder a una solicitud legal. Cada exportación y cada borrado que hace el personal se anota en un registro.
- **Tu código de respaldo:** si olvidas tu contraseña, solo tu código de respaldo abre tus chats anteriores. Sin tu contraseña y sin el código, tus chats anteriores se pierden para siempre. Sin excepciones: el personal no puede recuperarlos, nadie puede. Un invitado no tiene código de respaldo: sus chats se pierden para siempre cuando cierra la sesión, borra los datos del navegador o cuando su sesión termina después de 8 horas.
- **Cuánto tiempo:** si esta organización fija un número de días, un chat sin ninguna pregunta nueva durante esos días se borra. También puedes borrar un chat cuando quieras. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **A dónde va tu pregunta:** tu pregunta se responde en las computadoras de esta organización: su computadora principal y, si la organización las ha añadido, computadoras ayudantes. Una computadora ayudante que trabaja en tu pregunta puede leerla. Si el personal ha configurado un servidor de IA adicional (Strata) en otra computadora, tu pregunta también puede ir a esa computadora, y esa computadora puede leerla. Si el personal se ha unido al grupo de otra organización, tu pregunta también puede responderse en las computadoras de esa organización, y esa organización puede leerla.
- **Búsqueda en internet:** si aquí está configurada, la computadora principal puede buscar en internet antes de que responda la IA. Lo decide sola; no se te pregunta. Envía unas pocas palabras de búsqueda o una parte corta de tu pregunta a sitios de búsqueda externos, y abre algunas de las páginas que estos muestran. Las palabras salen de tu pregunta y a veces de mensajes anteriores del chat. No se añade tu nombre, pero un nombre que escribas puede acabar entre las palabras de búsqueda. Esos sitios ven la dirección de internet de la organización.
- **Servicio de IA de respaldo:** si el personal activa uno y las computadoras de la organización no pueden responder, tu pregunta se envía a ese servicio, junto con los mensajes anteriores del chat y el texto de internet que se haya encontrado. La línea bajo la respuesta dice qué servicio fue.
- **Modo Solo local:** si esta organización lo activa, no hay búsqueda en internet, ni servicio de respaldo, ni computadoras ayudantes, ni un servidor de IA en otra computadora ni computadoras de otra organización. Tu pregunta se queda en la computadora principal de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$new_es$,
    member_notice_version = member_notice_version + 1
WHERE btrim(replace(member_notice_md_en, E'\r\n', E'\n'), E' \t\r\n') IN (
    btrim($old_0017_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts, but they do not read your chats.
- **How long:** we keep chats for as long as the retention setting says, or until you delete a chat. Usage counts are kept for the organization's records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$old_0017_en$, E' \t\r\n'),
    btrim($old_0019_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Staff can see usage counts. They do not browse your chats, but they may export or delete a person's chats to answer a legal request, such as a public-records request. Every export and deletion is written in a records log.
- **How long:** chats are kept for the number of days this organization sets, or until you delete a chat. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$old_0019_en$, E' \t\r\n'),
    btrim($old_en$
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
$old_en$, E' \t\r\n'))
  AND btrim(replace(member_notice_md_es, E'\r\n', E'\n'), E' \t\r\n') IN (
    btrim($old_0017_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso, pero no lee tus chats.
- **Cuánto tiempo:** guardamos los chats durante el tiempo que indique la configuración de conservación, o hasta que borres un chat. Los conteos de uso se guardan para los registros de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$old_0017_es$, E' \t\r\n'),
    btrim($old_0019_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. El personal puede ver los conteos de uso. No revisa tus chats, pero puede exportarlos o borrar los chats de una persona para responder a una solicitud legal, como una solicitud de registros públicos. Cada exportación y cada borrado se anota en un registro.
- **Cuánto tiempo:** guardamos los chats durante el número de días que fija esta organización, o hasta que borres un chat. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$old_0019_es$, E' \t\r\n'),
    btrim($old_es$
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
$old_es$, E' \t\r\n'));

-- The daily totals look receipts up by time.
CREATE INDEX usage_receipts_created_idx ON usage_receipts (created_at);
