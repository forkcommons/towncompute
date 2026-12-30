-- A removed staff member is kept, with their chats and receipts, like a removed
-- member. Their address is moved aside so it can be used again.
ALTER TABLE people ADD COLUMN former_email text;

ALTER TABLE records_log DROP CONSTRAINT IF EXISTS records_log_action_check;
ALTER TABLE records_log ADD CONSTRAINT records_log_action_check
    CHECK (action IN ('retention_delete', 'export', 'delete_on_request', 'invite_reset',
                      'start_over', 'delete_unlocked', 'staff_removed'));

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
- **How long:** if this organization sets a number of days, a chat you have not used for that many days is deleted. You can also delete a chat yourself. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **Where your question goes:** your question is answered on this organization's computers: its main computer and, if the organization has added them, helper computers. A helper computer that works on your question can read it.
- **Web search:** if web search is set up here, the main computer may search the web before the AI answers. It decides this by itself; you are not asked. It sends a few search words, taken from your question and sometimes from earlier messages in the chat, to outside search sites, and it opens some of the pages they list. Your name is not added, but a name you type can end up in the search words. Those sites see the organization's internet address.
- **Backup AI service:** if staff turn one on and the organization's computers cannot answer, your question goes to that service, together with the earlier messages of the chat and any web text found for it. The line under the answer names the service.
- **Local-only mode:** if this organization turns it on, there is no web search, no backup service and no helper computer. Your question stays on the organization's main computer.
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
- **Cuánto tiempo:** si esta organización fija un número de días, un chat que no hayas usado durante esos días se borra. También puedes borrar un chat cuando quieras. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **A dónde va tu pregunta:** tu pregunta se responde en las computadoras de esta organización: su computadora principal y, si la organización las ha añadido, computadoras ayudantes. Una computadora ayudante que trabaja en tu pregunta puede leerla.
- **Búsqueda en internet:** si aquí está configurada, la computadora principal puede buscar en internet antes de que responda la IA. Lo decide sola; no se te pregunta. Envía unas pocas palabras de búsqueda, tomadas de tu pregunta y a veces de mensajes anteriores del chat, a sitios de búsqueda externos, y abre algunas de las páginas que estos muestran. No se añade tu nombre, pero un nombre que escribas puede acabar entre las palabras de búsqueda. Esos sitios ven la dirección de internet de la organización.
- **Servicio de IA de respaldo:** si el personal activa uno y las computadoras de la organización no pueden responder, tu pregunta se envía a ese servicio, junto con los mensajes anteriores del chat y el texto de internet que se haya encontrado. La línea bajo la respuesta dice qué servicio fue.
- **Modo Solo local:** si esta organización lo activa, no hay búsqueda en internet, ni servicio de respaldo, ni computadoras ayudantes. Tu pregunta se queda en la computadora principal de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$new_es$;

UPDATE org_settings
SET member_notice_md_en = CASE
        WHEN member_notice_md_en = $old_en$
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
$old_en$
        THEN $new_en$
# Privacy and terms

This organization runs an AI chat for its members. Here is what you should know before you use it.

- **What we store:** the questions you type and the answers (when this organization keeps chat history), and counts of how much each person uses, so we can share the cost fairly and keep the organization's records.
- **Who can see it:** you can see your own chats. Other members cannot. Your saved chats are locked with a key only you hold. Staff cannot read them, export them or get them from a backup made after they were locked. While the AI answers, the computer that answers reads your question. Staff can see usage counts, and how many chats you have and when. They may delete a person's chats to answer a legal request. Every export and deletion that staff make is written in a records log.
- **Your backup code:** if you forget your password, only your backup code opens your old chats. Without your password and without the code, your old chats are gone forever. No exceptions: staff cannot get them back, nobody can. A guest has no backup code: a guest's chats are gone forever when the guest signs out, clears the browser, or when the guest's sign-in ends after 8 hours.
- **How long:** if this organization sets a number of days, a chat you have not used for that many days is deleted. You can also delete a chat yourself. If this organization turns chat history off, your new chats are not saved. Usage counts and receipts are always kept for billing and records.
- **Where your question goes:** your question is answered on this organization's computers: its main computer and, if the organization has added them, helper computers. A helper computer that works on your question can read it.
- **Web search:** if web search is set up here, the main computer may search the web before the AI answers. It decides this by itself; you are not asked. It sends a few search words, taken from your question and sometimes from earlier messages in the chat, to outside search sites, and it opens some of the pages they list. Your name is not added, but a name you type can end up in the search words. Those sites see the organization's internet address.
- **Backup AI service:** if staff turn one on and the organization's computers cannot answer, your question goes to that service, together with the earlier messages of the chat and any web text found for it. The line under the answer names the service.
- **Local-only mode:** if this organization turns it on, there is no web search, no backup service and no helper computer. Your question stays on the organization's main computer.
- **AI answers can be wrong.** Check important facts before you rely on them. Do not paste secrets, passwords or other people's private information into a chat.
- **Acceptable use:** be polite and lawful. Do not use the chat to harass anyone, to break the law, or to make decisions that require a licensed professional.
- **Contact:** ask this organization's staff if you have a question about this notice.

By choosing "I agree" you accept this notice and these terms.
$new_en$
        ELSE member_notice_md_en END,
    member_notice_md_es = CASE
        WHEN member_notice_md_es = $old_es$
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
$old_es$
        THEN $new_es$
# Aviso de privacidad y condiciones

Esta organización ofrece un chat con inteligencia artificial a sus miembros. Esto es lo que conviene saber antes de usarlo.

- **Qué guardamos:** las preguntas que escribes y las respuestas (cuando esta organización guarda el historial del chat), y cuánto usa cada persona, para repartir el costo de forma justa y llevar los registros de la organización.
- **Quién puede verlo:** puedes ver tus propios chats. Otros miembros no pueden. Tus chats guardados están bloqueados con una clave que solo tienes tú. El personal no puede leerlos, exportarlos ni sacarlos de una copia de seguridad hecha después de bloquearlos. Mientras la IA responde, la computadora que responde lee tu pregunta. El personal puede ver los conteos de uso, y cuántos chats tienes y de qué fechas. Puede borrar los chats de una persona para responder a una solicitud legal. Cada exportación y cada borrado que hace el personal se anota en un registro.
- **Tu código de respaldo:** si olvidas tu contraseña, solo tu código de respaldo abre tus chats anteriores. Sin tu contraseña y sin el código, tus chats anteriores se pierden para siempre. Sin excepciones: el personal no puede recuperarlos, nadie puede. Un invitado no tiene código de respaldo: sus chats se pierden para siempre cuando cierra la sesión, borra los datos del navegador o cuando su sesión termina después de 8 horas.
- **Cuánto tiempo:** si esta organización fija un número de días, un chat que no hayas usado durante esos días se borra. También puedes borrar un chat cuando quieras. Si esta organización desactiva el historial, tus chats nuevos no se guardan. Los conteos de uso y los recibos se guardan siempre para la facturación y los registros.
- **A dónde va tu pregunta:** tu pregunta se responde en las computadoras de esta organización: su computadora principal y, si la organización las ha añadido, computadoras ayudantes. Una computadora ayudante que trabaja en tu pregunta puede leerla.
- **Búsqueda en internet:** si aquí está configurada, la computadora principal puede buscar en internet antes de que responda la IA. Lo decide sola; no se te pregunta. Envía unas pocas palabras de búsqueda, tomadas de tu pregunta y a veces de mensajes anteriores del chat, a sitios de búsqueda externos, y abre algunas de las páginas que estos muestran. No se añade tu nombre, pero un nombre que escribas puede acabar entre las palabras de búsqueda. Esos sitios ven la dirección de internet de la organización.
- **Servicio de IA de respaldo:** si el personal activa uno y las computadoras de la organización no pueden responder, tu pregunta se envía a ese servicio, junto con los mensajes anteriores del chat y el texto de internet que se haya encontrado. La línea bajo la respuesta dice qué servicio fue.
- **Modo Solo local:** si esta organización lo activa, no hay búsqueda en internet, ni servicio de respaldo, ni computadoras ayudantes. Tu pregunta se queda en la computadora principal de la organización.
- **Las respuestas de la IA pueden ser incorrectas.** Verifica los datos importantes antes de confiar en ellos. No pegues secretos, contraseñas ni información privada de otras personas en un chat.
- **Uso aceptable:** sé respetuoso y cumple la ley. No uses el chat para acosar a nadie, para infringir la ley ni para tomar decisiones que requieran un profesional autorizado.
- **Contacto:** pregunta al personal de esta organización si tienes dudas sobre este aviso.

Al elegir "Acepto", aceptas este aviso y estas condiciones.
$new_es$
        ELSE member_notice_md_es END,
    member_notice_version = member_notice_version + 1
WHERE member_notice_md_en = $old_en$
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
$old_en$
   OR member_notice_md_es = $old_es$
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
$old_es$;
