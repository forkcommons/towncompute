/* oxlint-disable react/only-export-components -- context module exports its hook */
import { createContext, useCallback, useContext, useMemo, useState } from 'react'
import type { ReactNode } from 'react'

/**
 * The member pages (sign-in, welcome, chat, invites, guest, reset) speak
 * English and Spanish. The dictionary is typed: every key in `en` must exist in
 * `es`, and a test fails if one is missing. Staff pages stay English in this
 * step.
 */
export const en = {
  'language.label': 'Language',
  'common.loading': 'Loading…',
  'common.tryAgain': 'Try again',
  'common.checkingSession': 'Checking session…',
  'common.sourceCode': 'Source code',
  'common.lucidSource': 'LUCID source',
  'strength.label': 'Password strength: {level}',
  'strength.0': 'Very weak',
  'strength.1': 'Weak',
  'strength.2': 'Fair',
  'strength.3': 'Good',
  'strength.4': 'Strong',

  'staff.dashboard': 'Staff dashboard',
  'staff.menu': 'Menu',
  'staff.close': 'Close',
  'staff.signedInAs': 'Signed in as {name}',
  'staff.signOut': 'Sign out',
  'staff.openChat': 'Open the chat',
  'nav.daily': 'Daily',
  'nav.money': 'Money',
  'nav.ai': 'AI and computers',
  'nav.admin': 'Admin',
  'nav.activity': 'Activity',
  'nav.people': 'People',
  'nav.guestInvites': 'Guest invites',
  'nav.reports': 'Problem reports',
  'nav.security': 'Sign-in security',
  'nav.allowance': 'Monthly allowance',
  'nav.machines': 'Your computers',
  'nav.providers': 'Backup AI services',
  'nav.status': 'System status',
  'nav.staff': 'Staff',
  'nav.staffActivity': 'Staff activity',
  'nav.settings': 'Settings',
  'nav.openReports': '{count} open',

  'signin.title': 'Sign in',
  'signin.intro': 'Sign in to ask questions.',
  'signin.email': 'Email',
  'signin.password': 'Password',
  'signin.submit': 'Sign in',
  'signin.signingIn': 'Signing in…',
  'signin.badCredentials': 'That email and password did not match.',
  'signin.inviteSummary': 'I have an invite link',
  'signin.inviteBody':
    'Open the link from the email or message you were sent. It takes you to a page where you choose your name and a password.',
  'signin.guestSummary': 'I have a guest code',
  'signin.guestCode': 'Guest code',
  'signin.continue': 'Continue',
  'signin.forgotSummary': 'Forgot your password?',
  'signin.forgotBody':
    'Enter your email and, if email is set up, we will send a reset link that works once for one hour.',
  'signin.forgotSend': 'Send a reset link',
  'signin.forgotSending': 'Sending…',
  'signin.forgotNote':
    'If that email is on file and email is set up, a reset link has been sent. If none arrives, ask a staff member.',
  'signin.foot':
    'No email set up? Ask a staff member of your organization to reset your password.',
  'signin.twoStepTitle': 'Enter your sign-in code',
  'signin.twoStepIntro':
    'Open your authenticator app and type its 6-digit code. You can also use one of your recovery codes.',
  'signin.twoStepCode': '6-digit code or recovery code',
  'signin.twoStepSubmit': 'Continue',
  'signin.twoStepChecking': 'Checking…',
  'signin.twoStepBad': 'That code did not match. Try again.',
  'signin.twoStepExpired': 'That took too long. Please sign in again.',
  'signin.back': 'Back to sign in',
  'signin.locked': 'Too many wrong passwords. Please try again in {minutes} minutes.',
  'signin.lockedOne': 'Too many wrong passwords. Please try again in 1 minute.',

  'invite.title': 'Join {org}',
  'invite.intro':
    'Choose your name and a password, then start chatting. This invite link works once.',
  'invite.staffTitle': 'Join {org} staff',
  'invite.staffIntro':
    'Choose your name and a password. This invite link works once.',
  'invite.expired':
    'This invite link has expired or was already used. Ask {org} staff for a new link.',
  'link.checking': 'Checking this link…',
  'invite.name': 'Your name',
  'invite.password': 'Password',
  'invite.passwordAgain': 'Password again',
  'invite.create': 'Create my account',
  'invite.joining': 'Joining…',
  'invite.error': 'Could not accept this invite',
  'invite.errName': 'Enter your name.',
  'invite.errPassword': 'Use at least 8 characters.',
  'invite.errConfirm': 'The passwords do not match.',

  'guest.title': 'Join {org} as a guest',
  'guest.intro':
    'Enter your name and email, then start chatting. Your invite works once and gives you up to 200 questions for 60 days.',
  'guest.name': 'Your name',
  'guest.email': 'Email',
  'guest.redeem': 'Start chatting',
  'guest.redeeming': 'Redeeming…',
  'guest.error': 'Could not redeem this invite',
  'guest.errName': 'Enter your name.',
  'guest.errEmail': 'Enter a valid email address.',

  'reset.title': 'Choose a new password',
  'reset.intro':
    'This link works once and for one hour. Signing in with the new password signs out every older session.',
  'reset.expired':
    'This reset link has expired or was already used. Ask {org} staff for a new link.',
  'reset.newPassword': 'New password',
  'reset.newPasswordAgain': 'New password again',
  'reset.save': 'Save my new password',
  'reset.saving': 'Saving…',
  'reset.error': 'Could not reset the password',

  'welcome.title': 'Before you start',
  'welcome.intro':
    'Before you start chatting, please read this notice from your organization.',
  'welcome.agree': 'I agree',
  'welcome.signOut': 'Sign out',
  'welcome.saving': 'Saving…',
  'welcome.error': 'Your acceptance could not be saved. Please try again.',

  'chat.newChat': 'New chat',
  'chat.chats': 'Chats',
  'chat.close': 'Close',
  'chat.yourChats': 'Your chats',
  'chat.chatList': 'Chats',
  'chat.emptyTitle': 'Ask anything',
  'chat.emptyBody':
    "Your answers come from this organization's own computers.",
  'chat.chatsHint': 'Your chats will appear here.',
  'chat.loadingChats': 'Loading your chats…',
  'chat.signOut': 'Sign out',
  'chat.copyReply': 'Copy reply',
  'chat.regenerate': 'Regenerate',
  'chat.thinking': 'Thinking…',
  'chat.conversation': 'Conversation',
  'chat.yourMessage': 'Your message',
  'chat.answer': 'Answer',
  'chat.inputLabel': 'Message',
  'chat.inputPlaceholder': 'Type a message. Enter sends, Shift+Enter adds a line.',
  'chat.inputPlaceholderTouch': 'Type your question',
  'chat.inputHelp': 'Press Enter to send, or Shift and Enter for a new line.',
  'chat.send': 'Send',
  'chat.webSearch': 'Search the web',
  'chat.searchedFor': 'Searched the web for: {phrases}',
  'chat.sources': 'Sources',
  'chat.noWebResults': 'No web results; answered without search.',
  'chat.stop': 'Stop',
  'chat.source': 'Source code',
  'chat.license': 'TownCompute is free software under AGPL-3.0-or-later.',
  'chat.lucidSource': 'The software that runs this',
  'chat.privacy': 'Privacy and terms',
  'chat.balance': '{amount} credits left this month',
  'chat.balanceStaff': '{dollars} ({credits} credits) left this month',
  'chat.balanceHelp': '1 credit = 1 cent; questions are charged in credits.',
  'chat.opening': 'Opening chat…',
  'chat.loadError': 'Your chats could not be loaded.',
  'chat.openError': 'That chat could not be opened.',
  'chat.newChatError': 'A new chat could not be started.',
  'chat.receipt': 'Answer record',
  'chat.model': 'AI model',
  'chat.notRecorded': 'not recorded',
  'chat.answeredLocal': "Answered on: this organization's computers",
  'chat.answeredPeer': 'Answered by: a computer in your group',
  'chat.answeredPeerVerified':
    'Answered by: a computer in your group (receipt verified)',
  'chat.answeredBackup': 'Answered by: backup provider {name}',
  'chat.stoppedEarly': 'The answer stopped early. Please try again.',
  'chat.waitingForSlot': 'Waiting for the AI to be ready…',
  'chat.genericError':
    'The AI is not reachable right now. Please try again in a minute.',
  'chat.insecureConnection':
    'This connection is not encrypted. Other people on this network could read your chats. Ask staff to turn on HTTPS.',
  'lock.codeEarlier':
    'Any earlier code does not work. Save this one.',
  'lock.signedInAs':
    'Signed in as {name}',
  'lock.signOutFailed':
    "You are still signed in. The sign-out did not reach the organization's computer. Please try again.",
  'lock.passwordBackup':
    'You now have a password. Enter it once to get a backup code. Then your chats are no longer tied to this browser.',
  'lock.passwordMakeStaff':
    'The chats you saved before you joined the staff will be locked with a key only you hold. Enter your password once to make the lock. Your organization can still read your staff chats.',
  'lock.guestForgot':
    'Forgot your password? Ask staff for a new invite, then open it in this browser.',
  'lock.guestLostSignIn':
    'The key to your old chats is only in the browser you used as a guest. If you still have it, sign in there with your password: your chats open, and you get a backup code. If not, you can delete the old chats and start over.',
  'lock.guestMismatch':
    "The lock on this organization's computer does not belong to the key in this browser, so your chats stay closed and nothing was sent. If you did not start over yourself, tell staff first. You can delete the old chats and start over.",
  'lock.startOverNot':
    'Your old chats were NOT deleted. Please try again.',
  'lock.startOverUnknown':
    'We could not check whether your old chats were deleted. Check your connection, then reload this page.',
  'lock.startOverChanged':
    'The lock on your chats was changed in another tab or on another device, so nothing was deleted now. Reload this page.',
  'lock.otherTitle':
    "Another person's chats will be lost",
  'lock.other':
    '{name} is signed in here as a guest, and their chats live only in this browser. If you sign in, their chats are GONE FOREVER.',
  'lock.otherSignIn':
    'Sign in and lose those chats',
  'lock.aGuest':
    'Someone',
  'chat.unreadable':
    'Chat that cannot be opened',
  'chat.openErrorBody':
    'Nothing was deleted. Try again, or open another chat.',
  'chat.openErrorLocked':
    'This chat is locked. Choose “Open my locked chats” first.',
  'invite.hasLock':
    'This link sets a new password. You will need your backup code to open your old chats. Without it they are gone forever.',
  'error.signed_in_changed':
    'Another person signed in on this browser. Nothing was sent. This page now shows their account.',
  'lock.opening': 'Opening your chats…',
  'lock.working': 'Working…',
  'lock.failedTitle': 'Your chats could not be opened',
  'lock.failed': 'Something went wrong. Nothing was lost. Please try again.',
  'lock.promise':
    "Your saved chats are locked with a key only you hold. Staff cannot read them, export them or get them from a backup made after they were locked. While the AI answers, the organization's computer reads your question.",
  'lock.warning':
    'Warning',
  'lock.codeTitle':
    'Save this backup code now',
  'lock.codeWarn1':
    'Your saved chats are locked. Only your password or this backup code can open them.',
  'lock.codeWarn2':
    'If you forget your password and do not have this code, your old chats are GONE FOREVER.',
  'lock.codeWarn3':
    'No exceptions. Staff cannot get them back. Nobody can.',
  'lock.codeOnce':
    'We show this code only once. Write it down or print it. Keep it in a safe place.',
  'lock.codeSaved':
    'I saved my backup code. I understand that if I lose both my password and this code, my old chats are gone forever.',
  'lock.print':
    'Print',
  'lock.continue':
    'Continue',
  'lock.passwordTitle': 'Enter your password',
  'lock.passwordMake':
    'Your saved chats will be locked with a key only you hold. Enter your password once to make the lock.',
  'lock.passwordOpen': 'Enter your password to open your saved chats.',
  'lock.needCode':
    'You will need your backup code to open your old chats. Without it they are gone forever.',
  'lock.needCodeMembers':
    'Members: you will need your backup code to open your old chats. Without it they are gone forever.',
  'lock.enterTitle':
    'Enter your backup code',
  'lock.enterIntro':
    'Your password was changed, so it does not open your old chats. Enter the backup code you saved. Your chats will then open with your new password.',
  'lock.code':
    'Backup code',
  'lock.codeWrong': 'That code did not open your chats. Check it and try again.',
  'lock.openChats': 'Open my chats',
  'lock.noCode': 'I do not have the code',
  'lock.startOver': 'Start over',
  'lock.voidTitle': 'This code does not work',
  'lock.void':
    'Your chats were locked in another tab or on another device first. Throw away the code you just saved. Only the backup code from that tab or device works.',
  'lock.startOverAsk': 'Start over without your old chats?',
  'lock.startOverAskBody':
    'Your old chats cannot be opened here. If you start over, you get new chats and lose the old ones.',
  'lock.startOverTitle':
    'Delete all your old chats?',
  'lock.startOverBody':
    'This deletes all your old chats forever. Nobody can get them back.',
  'lock.startOverConfirm':
    'Delete all my old chats forever',
  'lock.mismatchTitle': 'Something does not match',
  'lock.mismatch':
    "The lock on this organization's computer does not belong to the key in this browser, so your chats stay closed and nothing was sent. If you started over on another device, sign out and sign in again. If you did not, tell staff before you use the chat.",
  'lock.guestLostTitle': 'Your old chats cannot be opened',
  'lock.guestLost':
    "A guest's chats open only in the browser the guest joined with. The key is not in this browser. You can delete the old chats and start over.",
  'lock.guestTitle':
    'Your chats live only in this browser',
  'lock.guestWarn1':
    'You are a guest. You have no backup code.',
  'lock.guestWarn2':
    'If you sign out or clear this browser, your chats are GONE FOREVER. The same happens when your sign-in ends after 8 hours.',
  'lock.guestUnderstand':
    'I understand',
  'lock.guestSignOutTitle':
    'Sign out and lose your chats forever?',
  'lock.guestSignOut':
    'Your chats live only in this browser. If you sign out, they are GONE FOREVER. You have no backup code.',
  'lock.staffSignOut':
    'Your guest chats live only in this browser. If you sign out now, they are GONE FOREVER.',
  'lock.staffSaveCode':
    'To keep them, stay signed in, open the chat page and save your backup code.',
  'lock.guestReturn':
    'You need a new invite to come back.',
  'lock.staySignedIn': 'Stay signed in',

  'chat.staffNote': 'Your organization can read and export these chats.',
  'chat.staffOld':
    'Chats from before you joined the staff stay locked with a key only you hold. You can read them but not add to them.',
  'chat.staffUnlock': 'Open my locked chats',
  'chat.lockedTitle': 'Locked chat',

  'models.recommended': 'Recommended',
  'models.download': 'Download',
  'models.downloaded': 'Downloaded',
  'models.downloading': 'Getting {model}…',
  'models.ready': 'The model is ready.',
  'models.failed': 'The download failed: {message}',
  'models.useFromOllama': 'Use from Ollama',
  'models.useFromLmStudio': 'Use from LM Studio',
  'machines.allowedTitle': 'Models your group may run here',
  'machines.allowedHelp':
    'Tick a model to let other computers in your group use it on this machine. Only share models you are allowed to share.',
  'machines.allowedEmpty': 'No AI models are ready on this computer yet.',

  'code.copy': 'Copy',
  'code.copied': 'Copied',
  'code.copyAria': 'Copy code',
  'code.copiedAria': 'Code copied',

  'report.link': 'Report a problem',
  'report.title': 'Report a problem',
  'report.label': 'What went wrong?',
  'report.help':
    'Describe the problem. Please do not paste private messages; only this text is sent.',
  'report.contact': 'You may contact me about this',
  'report.cancel': 'Cancel',
  'report.send': 'Send',
  'report.sending': 'Sending…',
  'report.close': 'Close',
  'report.thanks': 'Thank you. Staff will see your report.',
  'report.errorEmpty': 'Please write what went wrong.',
  'report.errorTooLong': 'Please keep the message under 2,000 characters.',
  'report.errorRateLimited':
    'You have sent several reports in the last hour. Please try again later.',
  'report.errorBadRequest': 'Please check your report and try again.',
  'report.errorGeneric': 'Your report could not be sent. Please try again.',

  'error.notice_required': 'Please read and accept the notice first.',
  'error.account_paused': 'Your account is paused. Please contact your organization.',
  'error.allowance_exceeded':
    'You have used all the AI time for this month. Ask {org} staff for more.',
  'error.allowance_exceeded_reset':
    'You have used all the AI time for this month. It starts again on {date}. Ask {org} staff for more.',
  'org.this': 'this organization',
  'error.guest_limit': 'This guest invite has reached its limit.',
  'error.notice_version_changed': 'The notice changed. Please read the new version.',
  'error.guest_busy': 'Wait until your other questions are answered, then ask again.',
  'error.ai_busy': 'The AI is busy right now. Please try again in a minute.',
  'error.ai_not_configured': 'The AI is not set up yet.',
  'error.ai_error': 'The AI is not reachable right now. Please try again in a minute.',
  'error.local_only': 'This organization runs in local-only mode.',
  'error.locked': 'Too many wrong passwords. Please wait a few minutes, then try again.',
  'error.two_step_bad_code': 'That code did not match. Try again.',
  'error.two_step_setup_required': 'Set up two-step sign-in before using the dashboard.',
  'error.wrong_password': 'That password is not right.',
  'error.chat_key_required':
    'Your chats need a lock before they can be saved. Reload this page.',
  'error.chat_key_exists': 'Your chats already have a lock. Reload this page.',
  'error.chat_key_changed':
    'The lock on your chats does not match this page. Reload the page.',
  'error.chat_read_only':
    'This chat is locked and can only be read. Start a new chat.',
  'error.chat_too_long': 'This chat is too long to continue. Start a new chat.',
  'error.chat_lock_failed': 'The chat could not be locked, so it was not saved.',
  'error.generic': 'Something went wrong. Please try again.',
  'error.unreachable': 'TownCompute did not answer. Please try again in a moment.',
  'invite.onlyAdmin':
    'This is the only admin. Make another admin first. Nothing was changed.',
  'invite.shutOut':
    'This invite cannot be used because the account is paused. Ask your organization\u2019s staff.',
  'error.too_many_attempts': 'Too many attempts. Wait a few minutes and try again.',
  'error.allowance_unavailable':
    'We could not check your allowance just now. Please try again in a minute.',
  'error.two_step_check_failed':
    'We could not check two-step sign-in just now. Please try again in a minute.',
  'error.agent_access_storage_unavailable':
    'Could not save agent access settings right now. Please try again.',
  'error.delegated_agents_disabled':
    'Delegated agent access is disabled by the operator.',
  'error.human_only_gate':
    'Agent tokens cannot access human-only endpoints.',
  'error.public_agents_disabled':
    'Public agent access is disabled by the operator.',
  'error.rate_limited': 'Too many requests. Please try again shortly.',
  'error.render_error': 'Could not build the response right now.',
  'error.token_expired': 'This agent token has expired.',
  'error.token_not_found': 'Agent token not found.',
  'error.token_revoked': 'This agent token has been revoked.',
  'error.unauthorized': 'Sign in or provide a valid token to continue.',
  'error.proxy_visitor_unknown':
    'TownCompute could not tell whether you are on the local network, because a trusted proxy did not say who you are. Open this page through the proxy’s address, or remove the TOWNCOMPUTE_TRUSTED_PROXIES setting for the first setup.',
  'activity.energyEstimate':
    'Estimate: {factor} Wh per 1,000 tokens of answer (a token is about three quarters of a word), from published measurements',
  'activity.energySource': 'Source of the energy figure',

  'tour.open': 'Take the tour',
  'tour.step': 'Step {current} of {total}',
  'tour.skip': 'Skip',
  'tour.back': 'Back',
  'tour.next': 'Next',
  'tour.done': 'Done',
  'tour.activity.title': 'Activity',
  'tour.activity.body':
    'This page shows what people asked this month and how much AI time was used. Start here to see how busy things are.',
  'tour.people.title': 'People',
  'tour.people.body':
    'Add the people who may use the AI here, and see who is asking questions.',
  'tour.allowance.title': 'Monthly allowance',
  'tour.allowance.body':
    'Set how much AI time each person can use each month. When it runs out, they wait for the next month.',
  'tour.machines.title': 'Your computers',
  'tour.machines.body':
    'This list shows the computers that answer questions. Check that they are on and in your group.',
  'tour.providers.title': 'Backup AI services',
  'tour.providers.body':
    'If your own computers are busy, a backup service can answer instead. You can add one here.',
  'tour.status.title': 'System status',
  'tour.status.body':
    'This page says if something is broken. A coloured bar at the top also warns you.',
} as const

export type MessageKey = keyof typeof en
export type Lang = 'en' | 'es'

export const es: Record<MessageKey, string> = {
  'language.label': 'Idioma',
  'common.loading': 'Cargando…',
  'common.tryAgain': 'Intentar de nuevo',
  'common.checkingSession': 'Comprobando la sesión…',
  'common.sourceCode': 'Código fuente',
  'common.lucidSource': 'Código fuente de LUCID',
  'strength.label': 'Seguridad de la contraseña: {level}',
  'strength.0': 'Muy débil',
  'strength.1': 'Débil',
  'strength.2': 'Regular',
  'strength.3': 'Buena',
  'strength.4': 'Fuerte',

  'staff.dashboard': 'Panel del personal',
  'staff.menu': 'Menú',
  'staff.close': 'Cerrar',
  'staff.signedInAs': 'Sesión iniciada como {name}',
  'staff.signOut': 'Cerrar sesión',
  'staff.openChat': 'Abrir el chat',
  'nav.daily': 'Cada día',
  'nav.money': 'Dinero',
  'nav.ai': 'IA y computadoras',
  'nav.admin': 'Administración',
  'nav.activity': 'Actividad',
  'nav.people': 'Personas',
  'nav.guestInvites': 'Invitaciones de invitados',
  'nav.reports': 'Reportes de problemas',
  'nav.security': 'Seguridad de inicio de sesión',
  'nav.allowance': 'Límite mensual',
  'nav.machines': 'Tus computadoras',
  'nav.providers': 'Servicios de IA de respaldo',
  'nav.status': 'Estado del sistema',
  'nav.staff': 'Personal',
  'nav.staffActivity': 'Actividad del personal',
  'nav.settings': 'Configuración',
  'nav.openReports': '{count} abiertos',

  'signin.title': 'Iniciar sesión',
  'signin.intro': 'Inicia sesión para hacer preguntas.',
  'signin.email': 'Correo electrónico',
  'signin.password': 'Contraseña',
  'signin.submit': 'Iniciar sesión',
  'signin.signingIn': 'Iniciando sesión…',
  'signin.badCredentials': 'El correo y la contraseña no coinciden.',
  'signin.inviteSummary': 'Tengo un enlace de invitación',
  'signin.inviteBody':
    'Abre el enlace del correo o mensaje que recibiste. Te lleva a una página donde eliges tu nombre y una contraseña.',
  'signin.guestSummary': 'Tengo un código de invitado',
  'signin.guestCode': 'Código de invitado',
  'signin.continue': 'Continuar',
  'signin.forgotSummary': '¿Olvidaste tu contraseña?',
  'signin.forgotBody':
    'Escribe tu correo y, si el correo está configurado, te enviaremos un enlace que funciona una vez durante una hora.',
  'signin.forgotSend': 'Enviar un enlace',
  'signin.forgotSending': 'Enviando…',
  'signin.forgotNote':
    'Si ese correo está registrado y el correo está configurado, se ha enviado un enlace para restablecer la contraseña. Si no llega ninguno, pide ayuda al personal.',
  'signin.foot':
    '¿No hay correo configurado? Pide a una persona del personal de tu organización que restablezca tu contraseña.',
  'signin.twoStepTitle': 'Escribe tu código de inicio de sesión',
  'signin.twoStepIntro':
    'Abre tu aplicación de autenticación y escribe el código de 6 dígitos. También puedes usar uno de tus códigos de recuperación.',
  'signin.twoStepCode': 'Código de 6 dígitos o código de recuperación',
  'signin.twoStepSubmit': 'Continuar',
  'signin.twoStepChecking': 'Comprobando…',
  'signin.twoStepBad': 'El código no coincide. Inténtalo de nuevo.',
  'signin.twoStepExpired': 'Pasó demasiado tiempo. Vuelve a iniciar sesión.',
  'signin.back': 'Volver al inicio de sesión',
  'signin.locked':
    'Demasiadas contraseñas incorrectas. Inténtalo de nuevo en {minutes} minutos.',
  'signin.lockedOne':
    'Demasiadas contraseñas incorrectas. Inténtalo de nuevo en 1 minuto.',

  'invite.title': 'Únete a {org}',
  'invite.intro':
    'Elige tu nombre y una contraseña, y empieza a chatear. Este enlace de invitación funciona una sola vez.',
  'invite.staffTitle': 'Únete al personal de {org}',
  'invite.staffIntro':
    'Elige tu nombre y una contraseña. Este enlace de invitación funciona una sola vez.',
  'invite.expired':
    'Este enlace de invitación ha caducado o ya se usó. Pide al personal de {org} un enlace nuevo.',
  'link.checking': 'Comprobando este enlace…',
  'invite.name': 'Tu nombre',
  'invite.password': 'Contraseña',
  'invite.passwordAgain': 'Contraseña de nuevo',
  'invite.create': 'Crear mi cuenta',
  'invite.joining': 'Uniéndote…',
  'invite.error': 'No se pudo aceptar esta invitación',
  'invite.errName': 'Escribe tu nombre.',
  'invite.errPassword': 'Usa al menos 8 caracteres.',
  'invite.errConfirm': 'Las contraseñas no coinciden.',

  'guest.title': 'Únete a {org} como invitado',
  'guest.intro':
    'Escribe tu nombre y correo, y empieza a chatear. Tu invitación funciona una vez y te da hasta 200 preguntas por 60 días.',
  'guest.name': 'Tu nombre',
  'guest.email': 'Correo electrónico',
  'guest.redeem': 'Empezar a chatear',
  'guest.redeeming': 'Canjeando…',
  'guest.error': 'No se pudo canjear esta invitación',
  'guest.errName': 'Escribe tu nombre.',
  'guest.errEmail': 'Escribe un correo electrónico válido.',

  'reset.title': 'Elige una contraseña nueva',
  'reset.intro':
    'Este enlace funciona una vez y durante una hora. Al iniciar sesión con la contraseña nueva se cierran todas las sesiones anteriores.',
  'reset.expired':
    'Este enlace ha caducado o ya se usó. Pide al personal de {org} un enlace nuevo.',
  'reset.newPassword': 'Contraseña nueva',
  'reset.newPasswordAgain': 'Contraseña nueva de nuevo',
  'reset.save': 'Guardar mi contraseña nueva',
  'reset.saving': 'Guardando…',
  'reset.error': 'No se pudo restablecer la contraseña',

  'welcome.title': 'Antes de empezar',
  'welcome.intro':
    'Antes de empezar a chatear, lee este aviso de tu organización.',
  'welcome.agree': 'Acepto',
  'welcome.signOut': 'Cerrar sesión',
  'welcome.saving': 'Guardando…',
  'welcome.error': 'No se pudo guardar tu aceptación. Inténtalo de nuevo.',

  'chat.newChat': 'Chat nuevo',
  'chat.chats': 'Chats',
  'chat.close': 'Cerrar',
  'chat.yourChats': 'Tus chats',
  'chat.chatList': 'Chats',
  'chat.emptyTitle': 'Pregunta lo que quieras',
  'chat.emptyBody':
    'Las respuestas vienen de las computadoras de esta organización.',
  'chat.chatsHint': 'Tus chats aparecerán aquí.',
  'chat.loadingChats': 'Cargando tus chats…',
  'chat.signOut': 'Cerrar sesión',
  'chat.copyReply': 'Copiar respuesta',
  'chat.regenerate': 'Generar de nuevo',
  'chat.thinking': 'Pensando…',
  'chat.conversation': 'Conversación',
  'chat.yourMessage': 'Tu mensaje',
  'chat.answer': 'Respuesta',
  'chat.inputLabel': 'Mensaje',
  'chat.inputPlaceholder':
    'Escribe un mensaje. Enter envía, Mayús+Enter añade una línea.',
  'chat.inputPlaceholderTouch': 'Escribe tu pregunta',
  'chat.inputHelp':
    'Pulsa Enter para enviar, o Mayús y Enter para una línea nueva.',
  'chat.send': 'Enviar',
  'chat.webSearch': 'Buscar en la web',
  'chat.searchedFor': 'Se buscó en la web: {phrases}',
  'chat.sources': 'Fuentes',
  'chat.noWebResults': 'Sin resultados web; se respondió sin búsqueda.',
  'chat.stop': 'Detener',
  'chat.source': 'Código fuente',
  'chat.license': 'TownCompute es software libre bajo AGPL-3.0-or-later.',
  'chat.lucidSource': 'El software que hace esto posible',
  'chat.privacy': 'Privacidad y condiciones',
  'chat.balance': 'Quedan {amount} créditos este mes',
  'chat.balanceStaff': 'Quedan {dollars} ({credits} créditos) este mes',
  'chat.balanceHelp': '1 crédito = 1 centavo; las preguntas se cobran en créditos.',
  'chat.opening': 'Abriendo el chat…',
  'chat.loadError': 'No se pudieron cargar tus chats.',
  'chat.openError': 'No se pudo abrir ese chat.',
  'chat.newChatError': 'No se pudo empezar un chat nuevo.',
  'chat.receipt': 'Registro de la respuesta',
  'chat.model': 'Modelo de IA',
  'chat.notRecorded': 'no registrado',
  'chat.answeredLocal': 'Respondido en: las computadoras de esta organización',
  'chat.answeredPeer': 'Respondido por: una computadora de tu grupo',
  'chat.answeredPeerVerified':
    'Respondido por: una computadora de tu grupo (recibo verificado)',
  'chat.answeredBackup': 'Respondido por: proveedor de respaldo {name}',
  'chat.stoppedEarly': 'La respuesta se cortó. Inténtalo de nuevo.',
  'chat.waitingForSlot': 'Esperando a que la IA esté lista…',
  'chat.genericError':
    'La IA no está disponible ahora. Inténtalo de nuevo en un minuto.',
  'chat.insecureConnection':
    'Esta conexión no está cifrada. Otras personas en esta red podrían leer tus chats. Pide al personal que active HTTPS.',
  'lock.codeEarlier':
    'Cualquier código anterior no sirve. Guarda este.',
  'lock.signedInAs':
    'Sesión de {name}',
  'lock.signOutFailed':
    'Tu sesión sigue abierta. La computadora de la organización no recibió el cierre de sesión. Inténtalo de nuevo.',
  'lock.passwordBackup':
    'Ahora tienes una contraseña. Escríbela una vez para recibir un código de respaldo. Así tus chats ya no dependen de este navegador.',
  'lock.passwordMakeStaff':
    'Los chats que guardaste antes de entrar al personal se van a bloquear con una clave que solo tienes tú. Escribe tu contraseña una vez para crear el bloqueo. Tu organización sigue pudiendo leer tus chats del personal.',
  'lock.guestForgot':
    '¿Olvidaste tu contraseña? Pide al personal una invitación nueva y ábrela en este navegador.',
  'lock.guestLostSignIn':
    'La clave de tus chats anteriores está solo en el navegador que usaste como invitado. Si todavía lo tienes, inicia sesión ahí con tu contraseña: tus chats se abren y recibes un código de respaldo. Si no, puedes borrar los chats anteriores y empezar de cero.',
  'lock.guestMismatch':
    'El bloqueo en la computadora de esta organización no corresponde a la clave de este navegador, así que tus chats siguen cerrados y no se envió nada. Si no empezaste de cero, avisa primero al personal. Puedes borrar los chats anteriores y empezar de cero.',
  'lock.startOverNot':
    'Tus chats anteriores NO se borraron. Inténtalo de nuevo.',
  'lock.startOverUnknown':
    'No pudimos comprobar si tus chats anteriores se borraron. Revisa tu conexión y vuelve a cargar esta página.',
  'lock.startOverChanged':
    'El bloqueo de tus chats cambió en otra pestaña o en otro dispositivo, así que ahora no se borró nada. Vuelve a cargar esta página.',
  'lock.otherTitle':
    'Se perderán los chats de otra persona',
  'lock.other':
    '{name} tiene la sesión abierta aquí como invitado y sus chats existen solo en este navegador. Si inicias sesión, sus chats se PIERDEN PARA SIEMPRE.',
  'lock.otherSignIn':
    'Iniciar sesión y perder esos chats',
  'lock.aGuest':
    'Alguien',
  'chat.unreadable':
    'Chat que no se puede abrir',
  'chat.openErrorBody':
    'No se borró nada. Inténtalo de nuevo o abre otro chat.',
  'chat.openErrorLocked':
    'Este chat está bloqueado. Primero elige “Abrir mis chats bloqueados”.',
  'invite.hasLock':
    'Este enlace pone una contraseña nueva. Necesitarás tu código de respaldo para abrir tus chats anteriores. Sin él se pierden para siempre.',
  'error.signed_in_changed':
    'Otra persona inició sesión en este navegador. No se envió nada. Esta página muestra ahora su cuenta.',
  'lock.opening': 'Abriendo tus chats…',
  'lock.working': 'Un momento…',
  'lock.failedTitle': 'No se pudieron abrir tus chats',
  'lock.failed': 'Algo salió mal. No se perdió nada. Inténtalo de nuevo.',
  'lock.promise':
    'Tus chats guardados están bloqueados con una clave que solo tienes tú. El personal no puede leerlos, exportarlos ni sacarlos de una copia de seguridad hecha después de bloquearlos. Mientras la IA responde, la computadora de la organización lee tu pregunta.',
  'lock.warning':
    'Advertencia',
  'lock.codeTitle':
    'Guarda este código de respaldo ahora',
  'lock.codeWarn1':
    'Tus chats guardados están bloqueados. Solo tu contraseña o este código de respaldo pueden abrirlos.',
  'lock.codeWarn2':
    'Si olvidas tu contraseña y no tienes este código, tus chats anteriores se PIERDEN PARA SIEMPRE.',
  'lock.codeWarn3':
    'Sin excepciones. El personal no puede recuperarlos. Nadie puede.',
  'lock.codeOnce':
    'Mostramos este código una sola vez. Anótalo o imprímelo. Guárdalo en un lugar seguro.',
  'lock.codeSaved':
    'Guardé mi código de respaldo. Entiendo que si pierdo mi contraseña y también este código, mis chats anteriores se pierden para siempre.',
  'lock.print':
    'Imprimir',
  'lock.continue':
    'Continuar',
  'lock.passwordTitle': 'Escribe tu contraseña',
  'lock.passwordMake':
    'Tus chats guardados se van a bloquear con una clave que solo tienes tú. Escribe tu contraseña una vez para crear el bloqueo.',
  'lock.passwordOpen': 'Escribe tu contraseña para abrir tus chats guardados.',
  'lock.needCode':
    'Necesitarás tu código de respaldo para abrir tus chats anteriores. Sin él se pierden para siempre.',
  'lock.needCodeMembers':
    'Miembros: necesitarán su código de respaldo para abrir sus chats anteriores. Sin él se pierden para siempre.',
  'lock.enterTitle':
    'Escribe tu código de respaldo',
  'lock.enterIntro':
    'Tu contraseña cambió, así que no abre tus chats anteriores. Escribe el código de respaldo que guardaste. Después tus chats se abrirán con tu contraseña nueva.',
  'lock.code':
    'Código de respaldo',
  'lock.codeWrong': 'Ese código no abrió tus chats. Revísalo e inténtalo de nuevo.',
  'lock.openChats': 'Abrir mis chats',
  'lock.noCode': 'No tengo el código',
  'lock.startOver': 'Empezar de cero',
  'lock.voidTitle': 'Este código no sirve',
  'lock.void':
    'Tus chats se bloquearon primero en otra pestaña o en otro dispositivo. Tira el código que acabas de guardar. Solo sirve el código de respaldo de esa pestaña o dispositivo.',
  'lock.startOverAsk': '¿Empezar de cero sin tus chats anteriores?',
  'lock.startOverAskBody':
    'Tus chats anteriores no se pueden abrir aquí. Si empiezas de cero, tendrás chats nuevos y perderás los anteriores.',
  'lock.startOverTitle':
    '¿Borrar todos tus chats anteriores?',
  'lock.startOverBody':
    'Esto borra todos tus chats anteriores para siempre. Nadie puede recuperarlos.',
  'lock.startOverConfirm':
    'Borrar todos mis chats anteriores para siempre',
  'lock.mismatchTitle': 'Algo no coincide',
  'lock.mismatch':
    'El bloqueo en la computadora de esta organización no corresponde a la clave de este navegador, así que tus chats siguen cerrados y no se envió nada. Si empezaste de cero en otro dispositivo, cierra la sesión y vuelve a entrar. Si no lo hiciste, avisa al personal antes de usar el chat.',
  'lock.guestLostTitle': 'No se pueden abrir tus chats anteriores',
  'lock.guestLost':
    'Los chats de un invitado solo se abren en el navegador con el que entró. La clave no está en este navegador. Puedes borrar los chats anteriores y empezar de cero.',
  'lock.guestTitle':
    'Tus chats existen solo en este navegador',
  'lock.guestWarn1':
    'Entraste como invitado. No tienes código de respaldo.',
  'lock.guestWarn2':
    'Si cierras la sesión o borras los datos de este navegador, tus chats se PIERDEN PARA SIEMPRE. Lo mismo pasa cuando tu sesión termina, después de 8 horas.',
  'lock.guestUnderstand':
    'Entiendo',
  'lock.guestSignOutTitle':
    '¿Cerrar la sesión y perder tus chats para siempre?',
  'lock.guestSignOut':
    'Tus chats existen solo en este navegador. Si cierras la sesión, se PIERDEN PARA SIEMPRE. No tienes código de respaldo.',
  'lock.staffSignOut':
    'Tus chats de invitado existen solo en este navegador. Si cierras la sesión ahora, se PIERDEN PARA SIEMPRE.',
  'lock.staffSaveCode':
    'Para conservarlos, deja la sesión abierta, abre la página del chat y guarda tu código de respaldo.',
  'lock.guestReturn':
    'Necesitas una invitación nueva para volver.',
  'lock.staySignedIn': 'Seguir con la sesión abierta',

  'chat.staffNote': 'Tu organización puede leer y exportar estos chats.',
  'chat.staffOld':
    'Los chats de antes de que entraras al personal siguen bloqueados con una clave que solo tienes tú. Puedes leerlos, pero no añadirles nada.',
  'chat.staffUnlock': 'Abrir mis chats bloqueados',
  'chat.lockedTitle': 'Chat bloqueado',

  'models.recommended': 'Recomendado',
  'models.download': 'Descargar',
  'models.downloaded': 'Descargado',
  'models.downloading': 'Descargando {model}…',
  'models.ready': 'El modelo está listo.',
  'models.failed': 'La descarga falló: {message}',
  'models.useFromOllama': 'Usar desde Ollama',
  'models.useFromLmStudio': 'Usar desde LM Studio',
  'machines.allowedTitle': 'Modelos que tu grupo puede usar aquí',
  'machines.allowedHelp':
    'Marca un modelo para que otras computadoras de tu grupo lo usen en esta máquina. Comparte solo modelos que tengas permiso de compartir.',
  'machines.allowedEmpty': 'Todavía no hay modelos de IA listos en esta computadora.',

  'code.copy': 'Copiar',
  'code.copied': 'Copiado',
  'code.copyAria': 'Copiar código',
  'code.copiedAria': 'Código copiado',

  'report.link': 'Informar un problema',
  'report.title': 'Informar un problema',
  'report.label': '¿Qué salió mal?',
  'report.help':
    'Describe el problema. No pegues mensajes privados; solo se envía este texto.',
  'report.contact': 'Puedes contactarme sobre esto',
  'report.cancel': 'Cancelar',
  'report.send': 'Enviar',
  'report.sending': 'Enviando…',
  'report.close': 'Cerrar',
  'report.thanks': 'Gracias. El personal verá tu reporte.',
  'report.errorEmpty': 'Escribe qué salió mal.',
  'report.errorTooLong': 'Mantén el mensaje por debajo de 2000 caracteres.',
  'report.errorRateLimited':
    'Has enviado varios reportes en la última hora. Inténtalo de nuevo más tarde.',
  'report.errorBadRequest': 'Revisa tu reporte e inténtalo de nuevo.',
  'report.errorGeneric': 'No se pudo enviar tu reporte. Inténtalo de nuevo.',

  'error.notice_required': 'Primero lee y acepta el aviso.',
  'error.account_paused':
    'Tu cuenta está en pausa. Ponte en contacto con tu organización.',
  'error.allowance_exceeded':
    'Has usado todo el tiempo de IA de este mes. Pide más al personal de {org}.',
  'error.allowance_exceeded_reset':
    'Has usado todo el tiempo de IA de este mes. Vuelve a empezar el {date}. Pide más al personal de {org}.',
  'org.this': 'esta organización',
  'error.guest_limit': 'Esta invitación de invitado ha alcanzado su límite.',
  'error.notice_version_changed': 'El aviso cambió. Lee la versión nueva.',
  'error.guest_busy': 'Espera a que se respondan tus otras preguntas y vuelve a preguntar.',
  'error.ai_busy': 'La IA está ocupada ahora. Inténtalo de nuevo en un minuto.',
  'error.ai_not_configured': 'La IA aún no está configurada.',
  'error.ai_error': 'La IA no está disponible ahora. Inténtalo de nuevo en un minuto.',
  'error.local_only': 'Esta organización funciona en modo solo local.',
  'error.locked':
    'Demasiadas contraseñas incorrectas. Espera unos minutos e inténtalo de nuevo.',
  'error.two_step_bad_code': 'El código no coincide. Inténtalo de nuevo.',
  'error.two_step_setup_required':
    'Configura el inicio de sesión en dos pasos antes de usar el panel.',
  'error.wrong_password': 'Esa contraseña no es correcta.',
  'error.chat_key_required':
    'Tus chats necesitan un bloqueo antes de guardarse. Vuelve a cargar esta página.',
  'error.chat_key_exists':
    'Tus chats ya tienen un bloqueo. Vuelve a cargar esta página.',
  'error.chat_key_changed':
    'El bloqueo de tus chats no coincide con esta página. Vuelve a cargar la página.',
  'error.chat_read_only':
    'Este chat está bloqueado y solo se puede leer. Empieza un chat nuevo.',
  'error.chat_too_long':
    'Este chat es demasiado largo para continuar. Empieza un chat nuevo.',
  'error.chat_lock_failed': 'No se pudo bloquear el chat, así que no se guardó.',
  'error.generic': 'Algo salió mal. Inténtalo de nuevo.',
  'error.unreachable': 'TownCompute no respondió. Inténtalo de nuevo en un momento.',
  'invite.onlyAdmin':
    'Esta es la única cuenta de administrador. Primero haz administrador a otra persona. No se cambió nada.',
  'invite.shutOut':
    'No se puede usar esta invitación porque la cuenta está en pausa. Pregunta al personal de tu organización.',
  'error.too_many_attempts': 'Demasiados intentos. Espera unos minutos e inténtalo de nuevo.',
  'error.allowance_unavailable':
    'No pudimos revisar tu límite en este momento. Inténtalo de nuevo en un minuto.',
  'error.two_step_check_failed':
    'No pudimos revisar la verificación en dos pasos. Inténtalo de nuevo en un minuto.',
  'error.agent_access_storage_unavailable':
    'No pudimos guardar los ajustes de acceso para agentes en este momento. Inténtalo de nuevo.',
  'error.delegated_agents_disabled':
    'El acceso para agentes delegados está desactivado por el operador.',
  'error.human_only_gate':
    'Los tokens de agente no pueden usar pantallas solo para personas.',
  'error.public_agents_disabled':
    'El acceso público para agentes está desactivado por el operador.',
  'error.rate_limited':
    'Demasiadas solicitudes. Inténtalo de nuevo en un momento.',
  'error.render_error': 'No pudimos preparar la respuesta en este momento.',
  'error.token_expired': 'Este token de agente ha vencido.',
  'error.token_not_found': 'No se encontró el token de agente.',
  'error.token_revoked': 'Este token de agente fue revocado.',
  'error.unauthorized': 'Inicia sesión o usa un token válido para continuar.',
  'error.proxy_visitor_unknown':
    'TownCompute no pudo saber si estás en la red local, porque un proxy de confianza no dijo quién eres. Abre esta página con la dirección del proxy, o quita el ajuste TOWNCOMPUTE_TRUSTED_PROXIES durante la primera configuración.',
  'activity.energyEstimate':
    'Estimación: {factor} Wh por cada 1.000 tokens de respuesta (un token equivale a unas tres cuartas partes de una palabra), a partir de mediciones publicadas',
  'activity.energySource': 'Fuente de la cifra de energía',

  'tour.open': 'Hacer el recorrido',
  'tour.step': 'Paso {current} de {total}',
  'tour.skip': 'Omitir',
  'tour.back': 'Atrás',
  'tour.next': 'Siguiente',
  'tour.done': 'Listo',
  'tour.activity.title': 'Actividad',
  'tour.activity.body':
    'Esta página muestra qué preguntó la gente este mes y cuánto tiempo de IA se usó. Empieza aquí para ver cómo va todo.',
  'tour.people.title': 'Personas',
  'tour.people.body':
    'Aquí añades a las personas que pueden usar la IA y ves quién hace preguntas.',
  'tour.allowance.title': 'Límite mensual',
  'tour.allowance.body':
    'Configura cuánto tiempo de IA puede usar cada persona al mes. Cuando se acaba, esperan al mes siguiente.',
  'tour.machines.title': 'Tus computadoras',
  'tour.machines.body':
    'Esta lista muestra las computadoras que responden preguntas. Comprueba que estén encendidas y en tu grupo.',
  'tour.providers.title': 'Servicios de IA de respaldo',
  'tour.providers.body':
    'Si tus computadoras están ocupadas, un servicio de respaldo puede responder en su lugar. Puedes añadir uno aquí.',
  'tour.status.title': 'Estado del sistema',
  'tour.status.body':
    'Esta página dice si algo está roto. Una barra de color en la parte superior también te avisa.',
}

const STORAGE_KEY = 'tc_lang'

/** Saved choice first, then the browser language (`es*`), then English. */
export function resolveLanguage(
  saved: string | null | undefined,
  browserLanguage: string | null | undefined,
): Lang {
  if (saved === 'en' || saved === 'es') return saved
  if ((browserLanguage ?? '').toLowerCase().startsWith('es')) return 'es'
  return 'en'
}

function initialLanguage(): Lang {
  if (typeof window === 'undefined') return 'en'
  let saved: string | null = null
  try {
    saved = window.localStorage.getItem(STORAGE_KEY)
  } catch {
    // Storage can be refused; the browser language still decides.
  }
  return resolveLanguage(saved, window.navigator.language)
}

interface I18nValue {
  lang: Lang
  setLang: (lang: Lang) => void
  t: (key: MessageKey, vars?: Record<string, string | number>) => string
}

const I18nContext = createContext<I18nValue | null>(null)

export function I18nProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(initialLanguage)

  const setLang = useCallback((next: Lang) => {
    setLangState(next)
    try {
      window.localStorage.setItem(STORAGE_KEY, next)
    } catch {
      // The choice still applies to this tab.
    }
  }, [])

  const t = useCallback(
    (key: MessageKey, vars?: Record<string, string | number>) => {
      let text: string = (lang === 'es' ? es : en)[key] ?? en[key]
      for (const [name, value] of Object.entries(vars ?? {})) {
        text = text.split(`{${name}}`).join(String(value))
      }
      return text
    },
    [lang],
  )

  const value = useMemo(() => ({ lang, setLang, t }), [lang, setLang, t])

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>
}

export function useT(): I18nValue {
  const value = useContext(I18nContext)
  if (!value) throw new Error('useT outside I18nProvider')
  return value
}

/** Translate a service error code; unknown codes fall back to the message. */
export function serviceError(
  t: I18nValue['t'],
  code: string | null | undefined,
  fallback?: string,
  vars?: Record<string, string | number>,
): string {
  // Keys are stored as `error.<code>`; the plain code is never a key.
  const key = code ? (`error.${code}` as MessageKey) : null
  if (key && key in en) return t(key, vars)
  return fallback || t('error.generic')
}

/**
 * Turn a thrown service error into a translated, plain sentence. A known
 * `code` gets its own message; anything else shows the page's own wording
 * rather than raw English server text.
 */
export function serviceErrorText(
  t: I18nValue['t'],
  cause: unknown,
  fallbackKey: MessageKey,
): string {
  const code =
    cause &&
    typeof cause === 'object' &&
    'code' in cause &&
    typeof (cause as { code?: unknown }).code === 'string'
      ? (cause as { code: string }).code
      : null
  return serviceError(t, code, t(fallbackKey))
}

/** A visible English / Español switch. */
export function LanguageSwitch({ className }: { className?: string }) {
  const { lang, setLang, t } = useT()
  return (
    <div className={className ? `lang-switch ${className}` : 'lang-switch'}>
      <span className="sr-only">{t('language.label')}</span>
      <button
        type="button"
        className={`btn-link${lang === 'en' ? ' is-active' : ''}`}
        aria-pressed={lang === 'en'}
        onClick={() => setLang('en')}
      >
        English
      </button>
      <span aria-hidden="true">/</span>
      <button
        type="button"
        className={`btn-link${lang === 'es' ? ' is-active' : ''}`}
        aria-pressed={lang === 'es'}
        onClick={() => setLang('es')}
      >
        Español
      </button>
    </div>
  )
}
