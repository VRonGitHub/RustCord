//! RustCord's own interface in the language picked in Settings > Language
//! (Discord's locale for your account): French, Spanish, Brazilian
//! Portuguese, German and Italian so far. English is the source text; each
//! row below gives a label's translations, and `tr` looks the English up.
//! Text that isn't in the table yet stays English.

use std::collections::HashMap;
use std::fmt::Display;

// One table per part of the app, so each can be filled on its own.
mod chat;
mod community_safety;
mod guild;
mod misc1;
mod misc2;
mod server_settings;
mod settings;
mod voice;

/// Every table: the shared one first, so its wording wins where a label
/// appears in more than one.
const TABLES: [&[(&str, [&str; 5])]; 9] = [ROWS, settings::ROWS, server_settings::ROWS, community_safety::ROWS, guild::ROWS, chat::ROWS, voice::ROWS, misc1::ROWS, misc2::ROWS];
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// Columns of [`ROWS`], in order.
const LANGS: [&str; 5] = ["fr", "es", "pt", "de", "it"];
/// No translation: English.
const ENGLISH: usize = usize::MAX;

static CURRENT: AtomicUsize = AtomicUsize::new(ENGLISH);

/// British English ("5 December 2026"); other English writes dates the US way.
static BRITISH: AtomicBool = AtomicBool::new(false);

/// Follow Discord's locale ("fr", "es-ES", "es-419", "pt-BR", "de", "it"…).
pub fn set_locale(locale: &str) {
    let i = lang_index(locale);
    BRITISH.store(locale == "en-GB", Ordering::Relaxed);
    if CURRENT.swap(i, Ordering::Relaxed) != i {
        log::info!("language: RustCord in {}", if i == ENGLISH { "English" } else { LANGS[i] });
    }
}

/// `english` in RustCord's language (as it is, where there's no translation).
pub fn tr(english: &str) -> &str {
    tr_in(CURRENT.load(Ordering::Relaxed), english)
}

/// The column of [`ROWS`] for a Discord locale; [`ENGLISH`] for one with none.
fn lang_index(locale: &str) -> usize {
    let lang = locale.split('-').next().unwrap_or("").to_ascii_lowercase();
    LANGS.iter().position(|l| *l == lang).unwrap_or(ENGLISH)
}

fn tr_in(i: usize, english: &str) -> &str {
    if i == ENGLISH {
        return english;
    }
    static BY_LANG: OnceLock<Vec<HashMap<&'static str, &'static str>>> = OnceLock::new();
    let tables = BY_LANG.get_or_init(|| {
        (0..LANGS.len())
            .map(|l| {
                let mut map = HashMap::new();
                for (en, t) in TABLES.iter().flat_map(|t| t.iter()) {
                    map.entry(*en).or_insert(t[l]);
                }
                map
            })
            .collect()
    });
    tables[i].get(english).copied().unwrap_or(english)
}

/// A sentence with values in it: `template` (English, with `{name}`
/// placeholders) translated, then each placeholder replaced by its value.
/// `trf("{n} members", &[("n", &count)])`.
pub fn trf(template: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = tr(template).to_string();
    for (key, value) in args {
        out = out.replace(&format!("{{{key}}}"), &value.to_string());
    }
    out
}

// Dates as Discord writes them in each language.
const MONTHS: [[&str; 12]; 6] = [
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"],
    ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"],
    ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"],
    ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"],
    ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"],
];
const WEEKDAYS: [[&str; 7]; 6] = [
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
    ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"],
    ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"],
    ["segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado", "domingo"],
    ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"],
    ["lunedì", "martedì", "mercoledì", "giovedì", "venerdì", "sabato", "domenica"],
];

/// How dates are written: 0 US English, 1 British English, 2.. French, Spanish…
fn date_style() -> usize {
    match CURRENT.load(Ordering::Relaxed) {
        ENGLISH => usize::from(BRITISH.load(Ordering::Relaxed)),
        i => i + 2,
    }
}

/// "December 5, 2026", "5 December 2026", "5 décembre 2026", "5. Dezember 2026"…
pub fn date_long(d: impl chrono::Datelike) -> String {
    date_long_in(date_style(), d)
}

fn date_long_in(style: usize, d: impl chrono::Datelike) -> String {
    let (day, year) = (d.day(), d.year());
    let month = MONTHS[style.saturating_sub(1)][d.month0() as usize];
    match style {
        0 => format!("{month} {day}, {year}"),
        3 | 4 => format!("{day} de {month} de {year}"),
        5 => format!("{day}. {month} {year}"),
        _ => format!("{day} {month} {year}"),
    }
}

/// [`date_long`] with the weekday: "Friday, December 5, 2026", "vendredi 5 décembre 2026".
pub fn date_full(d: impl chrono::Datelike) -> String {
    let style = date_style();
    // (French and Italian put no comma after the weekday.)
    let sep = if matches!(style, 2 | 6) { " " } else { ", " };
    format!("{}{sep}{}", weekday(&d), date_long_in(style, d))
}

/// The day of the week: "Friday", "vendredi"…
pub fn weekday(d: &impl chrono::Datelike) -> &'static str {
    WEEKDAYS[date_style().saturating_sub(1)][d.weekday().num_days_from_monday() as usize]
}

/// "12/05/2026" (US), "05.12.2026" (German), "05/12/2026" (the rest).
pub fn date_numeric(d: impl chrono::Datelike) -> String {
    let (day, month, year) = (d.day(), d.month(), d.year());
    match date_style() {
        0 => format!("{month:02}/{day:02}/{year}"),
        5 => format!("{day:02}.{month:02}.{year}"),
        _ => format!("{day:02}/{month:02}/{year}"),
    }
}

/// English, then French, Spanish, Brazilian Portuguese, German, Italian.
const ROWS: &[(&str, [&str; 5])] = &[
    // Settings: groups and pages.
    ("General", ["Général", "General", "Geral", "Allgemein", "Generali"]),
    ("Billing", ["Facturation", "Facturación", "Cobrança", "Abrechnung", "Fatturazione"]),
    ("Experience", ["Expérience", "Experiencia", "Experiência", "Erlebnis", "Esperienza"]),
    ("Games & Apps", ["Jeux et applis", "Juegos y aplicaciones", "Jogos e apps", "Spiele & Apps", "Giochi e app"]),
    ("Other", ["Autre", "Otros", "Outros", "Sonstiges", "Altro"]),
    ("Account", ["Compte", "Cuenta", "Conta", "Konto", "Account"]),
    ("Data & Privacy", ["Données et confidentialité", "Datos y privacidad", "Dados e privacidade", "Daten & Privatsphäre", "Dati e privacy"]),
    ("Messaging Permissions", ["Autorisations de messagerie", "Permisos de mensajería", "Permissões de mensagens", "Nachrichtenberechtigungen", "Autorizzazioni messaggi"]),
    ("Notifications", ["Notifications", "Notificaciones", "Notificações", "Benachrichtigungen", "Notifiche"]),
    ("Server Boost", ["Boost de serveur", "Mejora de servidor", "Impulso de servidor", "Server-Boost", "Potenziamento server"]),
    ("Subscriptions", ["Abonnements", "Suscripciones", "Assinaturas", "Abonnements", "Abbonamenti"]),
    ("Gift Inventory", ["Inventaire de cadeaux", "Inventario de regalos", "Inventário de presentes", "Geschenkinventar", "Inventario regali"]),
    ("Voice & Video", ["Voix et vidéo", "Voz y vídeo", "Voz e vídeo", "Sprach- & Videochat", "Voce e video"]),
    ("Appearance", ["Apparence", "Apariencia", "Aparência", "Darstellung", "Aspetto"]),
    ("Accessibility", ["Accessibilité", "Accesibilidad", "Acessibilidade", "Barrierefreiheit", "Accessibilità"]),
    ("System", ["Système", "Sistema", "Sistema", "System", "Sistema"]),
    ("Language & Time", ["Langue et heure", "Idioma y hora", "Idioma e hora", "Sprache & Uhrzeit", "Lingua e ora"]),
    ("Activity Privacy", ["Confidentialité de l'activité", "Privacidad de la actividad", "Privacidade da atividade", "Aktivitätsprivatsphäre", "Privacy delle attività"]),
    ("Connected Apps", ["Applis connectées", "Aplicaciones conectadas", "Apps conectados", "Verbundene Apps", "App collegate"]),
    ("Developer", ["Développeur", "Desarrollador", "Desenvolvedor", "Entwickler", "Sviluppatore"]),
    ("Rencord Plugins", ["Plugins Rencord", "Plugins de Rencord", "Plugins do Rencord", "Rencord-Plugins", "Plugin Rencord"]),
    ("Themes", ["Thèmes", "Temas", "Temas", "Designs", "Temi"]),
    ("Process Viewer", ["Processus", "Visor de procesos", "Visualizador de processos", "Prozessanzeige", "Visualizzatore processi"]),
    ("Experimental", ["Expérimental", "Experimental", "Experimental", "Experimentell", "Sperimentale"]),
    ("About", ["À propos", "Acerca de", "Sobre", "Über", "Informazioni"]),
    ("Profiles", ["Profils", "Perfiles", "Perfis", "Profile", "Profili"]),
    // Settings: sections.
    ("Account Info", ["Informations du compte", "Información de la cuenta", "Informações da conta", "Kontoinformationen", "Informazioni account"]),
    ("Password & Security", ["Mot de passe et sécurité", "Contraseña y seguridad", "Senha e segurança", "Passwort & Sicherheit", "Password e sicurezza"]),
    ("Account Status", ["Statut du compte", "Estado de la cuenta", "Status da conta", "Kontostatus", "Stato account"]),
    ("Family Centre", ["Centre familial", "Centro familiar", "Central da família", "Familienzentrum", "Centro famiglia"]),
    ("Profile Privacy", ["Confidentialité du profil", "Privacidad del perfil", "Privacidade do perfil", "Profilprivatsphäre", "Privacy del profilo"]),
    ("Content Filters", ["Filtres de contenu", "Filtros de contenido", "Filtros de conteúdo", "Inhaltsfilter", "Filtri contenuti"]),
    ("Spam Filters", ["Filtres anti-spam", "Filtros de spam", "Filtros de spam", "Spamfilter", "Filtri spam"]),
    ("Direct Messages", ["Messages privés", "Mensajes directos", "Mensagens diretas", "Direktnachrichten", "Messaggi diretti"]),
    ("Friend Requests", ["Demandes d'ami", "Solicitudes de amistad", "Pedidos de amizade", "Freundschaftsanfragen", "Richieste di amicizia"]),
    ("Ignore & Block", ["Ignorer et bloquer", "Ignorar y bloquear", "Ignorar e bloquear", "Ignorieren & Blockieren", "Ignora e blocca"]),
    ("Overview", ["Vue d'ensemble", "Resumen", "Visão geral", "Übersicht", "Panoramica"]),
    ("Sounds", ["Sons", "Sonidos", "Sons", "Sounds", "Suoni"]),
    ("Badges", ["Badges", "Insignias", "Insígnias", "Abzeichen", "Badge"]),
    ("Email", ["E-mail", "Correo electrónico", "E-mail", "E-Mail", "Email"]),
    ("Advanced", ["Avancé", "Avanzado", "Avançado", "Erweitert", "Avanzate"]),
    ("Voice", ["Voix", "Voz", "Voz", "Sprache", "Voce"]),
    ("Camera", ["Caméra", "Cámara", "Câmera", "Kamera", "Fotocamera"]),
    ("Streaming", ["Streaming", "Transmisión", "Transmissão", "Streaming", "Streaming"]),
    ("Soundboard", ["Soundboard", "Panel de sonidos", "Painel de sons", "Soundboard", "Soundboard"]),
    ("Theme", ["Thème", "Tema", "Tema", "Design", "Tema"]),
    ("App Icon", ["Icône de l'appli", "Icono de la aplicación", "Ícone do app", "App-Symbol", "Icona dell'app"]),
    ("Messages", ["Messages", "Mensajes", "Mensagens", "Nachrichten", "Messaggi"]),
    ("Chat Box", ["Zone de discussion", "Cuadro de chat", "Caixa de chat", "Chatfeld", "Casella di chat"]),
    ("Search", ["Rechercher", "Buscar", "Pesquisar", "Suchen", "Cerca"]),
    ("Streamer Mode", ["Mode streamer", "Modo streamer", "Modo streamer", "Streamer-Modus", "Modalità streamer"]),
    ("Text Readability", ["Lisibilité du texte", "Legibilidad del texto", "Legibilidade do texto", "Lesbarkeit", "Leggibilità del testo"]),
    ("Reduced Motion", ["Animations réduites", "Movimiento reducido", "Movimento reduzido", "Reduzierte Bewegung", "Movimento ridotto"]),
    ("Custom Keybinds", ["Raccourcis personnalisés", "Atajos personalizados", "Atalhos personalizados", "Eigene Tastenkürzel", "Scorciatoie personalizzate"]),
    ("Default Keybinds", ["Raccourcis par défaut", "Atajos predeterminados", "Atalhos padrão", "Standard-Tastenkürzel", "Scorciatoie predefinite"]),
    ("Connections", ["Connexions", "Conexiones", "Conexões", "Verknüpfungen", "Collegamenti"]),
    ("Select a Language", ["Choisir une langue", "Selecciona un idioma", "Selecione um idioma", "Sprache auswählen", "Seleziona una lingua"]),
    ("Time format", ["Format de l'heure", "Formato de hora", "Formato de hora", "Zeitformat", "Formato ora"]),
    ("12-hour", ["12 heures", "12 horas", "12 horas", "12-Stunden", "12 ore"]),
    ("24-hour", ["24 heures", "24 horas", "24 horas", "24-Stunden", "24 ore"]),
    // Messages' menu.
    ("Add Reaction", ["Ajouter une réaction", "Añadir reacción", "Adicionar reação", "Reaktion hinzufügen", "Aggiungi reazione"]),
    ("Edit Message", ["Modifier le message", "Editar mensaje", "Editar mensagem", "Nachricht bearbeiten", "Modifica messaggio"]),
    ("Reply", ["Répondre", "Responder", "Responder", "Antworten", "Rispondi"]),
    ("Forward", ["Transférer", "Reenviar", "Encaminhar", "Weiterleiten", "Inoltra"]),
    ("Create Thread", ["Créer un fil", "Crear hilo", "Criar tópico", "Thread erstellen", "Crea thread"]),
    ("Copy Text", ["Copier le texte", "Copiar texto", "Copiar texto", "Text kopieren", "Copia testo"]),
    ("View Reactions", ["Voir les réactions", "Ver reacciones", "Ver reações", "Reaktionen anzeigen", "Visualizza reazioni"]),
    ("Pin Message", ["Épingler le message", "Fijar mensaje", "Fixar mensagem", "Nachricht anpinnen", "Fissa messaggio"]),
    ("Unpin Message", ["Désépingler le message", "Desfijar mensaje", "Desafixar mensagem", "Nachricht lösen", "Rimuovi messaggio fissato"]),
    ("Mark Unread", ["Marquer comme non lu", "Marcar como no leído", "Marcar como não lida", "Als ungelesen markieren", "Segna come non letto"]),
    ("Copy Message Link", ["Copier le lien du message", "Copiar enlace del mensaje", "Copiar link da mensagem", "Nachrichtenlink kopieren", "Copia link del messaggio"]),
    ("Speak Message", ["Lire le message", "Leer mensaje en voz alta", "Ler mensagem em voz alta", "Nachricht vorlesen", "Leggi messaggio"]),
    ("Delete Message", ["Supprimer le message", "Eliminar mensaje", "Excluir mensagem", "Nachricht löschen", "Elimina messaggio"]),
    ("Copy Image", ["Copier l'image", "Copiar imagen", "Copiar imagem", "Bild kopieren", "Copia immagine"]),
    ("Save Image", ["Enregistrer l'image", "Guardar imagen", "Salvar imagem", "Bild speichern", "Salva immagine"]),
    ("Copy Link", ["Copier le lien", "Copiar enlace", "Copiar link", "Link kopieren", "Copia link"]),
    ("Open Link", ["Ouvrir le lien", "Abrir enlace", "Abrir link", "Link öffnen", "Apri link"]),
    ("Copy Message ID", ["Copier l'identifiant du message", "Copiar ID del mensaje", "Copiar ID da mensagem", "Nachrichten-ID kopieren", "Copia ID messaggio"]),
    // Servers', channels' and folders' menus.
    ("Mark as Read", ["Marquer comme lu", "Marcar como leído", "Marcar como lido", "Als gelesen markieren", "Segna come letto"]),
    ("Mark As Read", ["Marquer comme lu", "Marcar como leído", "Marcar como lido", "Als gelesen markieren", "Segna come letto"]),
    ("Invite to Server", ["Inviter sur le serveur", "Invitar al servidor", "Convidar para o servidor", "Auf den Server einladen", "Invita nel server"]),
    ("Invite to Channel", ["Inviter dans le salon", "Invitar al canal", "Convidar para o canal", "In den Kanal einladen", "Invita nel canale"]),
    ("Invite to Voice", ["Inviter en vocal", "Invitar al canal de voz", "Convidar para a voz", "Zum Sprachkanal einladen", "Invita in vocale"]),
    ("Mute Server", ["Rendre le serveur muet", "Silenciar servidor", "Silenciar servidor", "Server stummschalten", "Silenzia server"]),
    ("Unmute Server", ["Réactiver le serveur", "Dejar de silenciar servidor", "Reativar servidor", "Server-Stummschaltung aufheben", "Riattiva server"]),
    ("Unmute Channel", ["Réactiver le salon", "Dejar de silenciar canal", "Reativar canal", "Kanal-Stummschaltung aufheben", "Riattiva canale"]),
    ("Notification Settings", ["Paramètres de notification", "Ajustes de notificaciones", "Configurações de notificação", "Benachrichtigungseinstellungen", "Impostazioni notifiche"]),
    ("Hide Muted Channels", ["Masquer les salons muets", "Ocultar canales silenciados", "Ocultar canais silenciados", "Stummgeschaltete Kanäle ausblenden", "Nascondi canali silenziati"]),
    ("Show All Channels", ["Afficher tous les salons", "Mostrar todos los canales", "Mostrar todos os canais", "Alle Kanäle anzeigen", "Mostra tutti i canali"]),
    ("Server Settings", ["Paramètres du serveur", "Ajustes del servidor", "Configurações do servidor", "Servereinstellungen", "Impostazioni server"]),
    ("Privacy Settings", ["Paramètres de confidentialité", "Ajustes de privacidad", "Configurações de privacidade", "Privatsphäreeinstellungen", "Impostazioni privacy"]),
    ("Server Profile", ["Profil de serveur", "Perfil del servidor", "Perfil do servidor", "Serverprofil", "Profilo server"]),
    ("Create Channel", ["Créer un salon", "Crear canal", "Criar canal", "Kanal erstellen", "Crea canale"]),
    ("Create Category", ["Créer une catégorie", "Crear categoría", "Criar categoria", "Kategorie erstellen", "Crea categoria"]),
    ("Create Event", ["Créer un évènement", "Crear evento", "Criar evento", "Event erstellen", "Crea evento"]),
    ("Leave Server", ["Quitter le serveur", "Abandonar servidor", "Sair do servidor", "Server verlassen", "Lascia server"]),
    ("Copy Server ID", ["Copier l'identifiant du serveur", "Copiar ID del servidor", "Copiar ID do servidor", "Server-ID kopieren", "Copia ID server"]),
    ("All Messages", ["Tous les messages", "Todos los mensajes", "Todas as mensagens", "Alle Nachrichten", "Tutti i messaggi"]),
    ("Only @mentions", ["Seulement les @mentions", "Solo @menciones", "Apenas @menções", "Nur @Erwähnungen", "Solo @menzioni"]),
    ("Nothing", ["Rien", "Nada", "Nada", "Nichts", "Niente"]),
    ("Use Category Default", ["Paramètre de la catégorie", "Usar ajuste de la categoría", "Usar padrão da categoria", "Kategorie-Standard verwenden", "Usa predefinito della categoria"]),
    ("Suppress @everyone and @here", ["Ignorer @everyone et @here", "Silenciar @everyone y @here", "Suprimir @everyone e @here", "@everyone und @here unterdrücken", "Sopprimi @everyone e @here"]),
    ("Suppress All Role @mentions", ["Ignorer toutes les @mentions de rôle", "Silenciar todas las @menciones de rol", "Suprimir todas as @menções de cargo", "Alle Rollen-@Erwähnungen unterdrücken", "Sopprimi tutte le @menzioni di ruolo"]),
    ("Suppress Highlights", ["Ignorer les temps forts", "Silenciar destacados", "Suprimir destaques", "Highlights unterdrücken", "Sopprimi i momenti salienti"]),
    ("Mute New Events", ["Rendre muets les nouveaux évènements", "Silenciar eventos nuevos", "Silenciar novos eventos", "Neue Events stummschalten", "Silenzia nuovi eventi"]),
    ("Mobile Push Notifications", ["Notifications push sur mobile", "Notificaciones push en el móvil", "Notificações push no celular", "Mobile Push-Benachrichtigungen", "Notifiche push su mobile"]),
    ("Move to...", ["Déplacer vers…", "Mover a…", "Mover para…", "Verschieben nach…", "Sposta in…"]),
    ("Mute Category", ["Rendre la catégorie muette", "Silenciar categoría", "Silenciar categoria", "Kategorie stummschalten", "Silenzia categoria"]),
    ("Unmute Category", ["Réactiver la catégorie", "Dejar de silenciar categoría", "Reativar categoria", "Kategorie-Stummschaltung aufheben", "Riattiva categoria"]),
    ("Collapse Category", ["Réduire la catégorie", "Contraer categoría", "Recolher categoria", "Kategorie einklappen", "Comprimi categoria"]),
    ("Collapse All Categories", ["Réduire toutes les catégories", "Contraer todas las categorías", "Recolher todas as categorias", "Alle Kategorien einklappen", "Comprimi tutte le categorie"]),
    ("Use Server Default", ["Paramètre du serveur", "Usar ajuste del servidor", "Usar padrão do servidor", "Server-Standard verwenden", "Usa predefinito del server"]),
    ("Edit Category", ["Modifier la catégorie", "Editar categoría", "Editar categoria", "Kategorie bearbeiten", "Modifica categoria"]),
    ("Copy Category ID", ["Copier l'identifiant de la catégorie", "Copiar ID de la categoría", "Copiar ID da categoria", "Kategorie-ID kopieren", "Copia ID categoria"]),
    ("Category ID copied.", ["Identifiant de la catégorie copié.", "ID de la categoría copiado.", "ID da categoria copiado.", "Kategorie-ID kopiert.", "ID della categoria copiato."]),
    ("Add to Channel List", ["Ajouter à la liste des salons", "Añadir a la lista de canales", "Adicionar à lista de canais", "Zur Kanalliste hinzufügen", "Aggiungi all'elenco dei canali"]),
    ("Remove from Channel List", ["Retirer de la liste des salons", "Quitar de la lista de canales", "Remover da lista de canais", "Aus der Kanalliste entfernen", "Rimuovi dall'elenco dei canali"]),
    // People's and DMs' menus.
    ("Profile", ["Profil", "Perfil", "Perfil", "Profil", "Profilo"]),
    ("Mention", ["Mentionner", "Mencionar", "Mencionar", "Erwähnen", "Menziona"]),
    ("Message", ["Message", "Mensaje", "Mensagem", "Nachricht", "Messaggio"]),
    ("Call", ["Appeler", "Llamar", "Ligar", "Anrufen", "Chiama"]),
    ("Add Note", ["Ajouter une note", "Añadir nota", "Adicionar nota", "Notiz hinzufügen", "Aggiungi nota"]),
    ("Close DM", ["Fermer le MP", "Cerrar MD", "Fechar MD", "DN schließen", "Chiudi MD"]),
    ("Remove Friend", ["Retirer l'ami", "Eliminar amigo", "Remover amigo", "Freund entfernen", "Rimuovi amico"]),
    ("Block", ["Bloquer", "Bloquear", "Bloquear", "Blockieren", "Blocca"]),
    ("Unblock", ["Débloquer", "Desbloquear", "Desbloquear", "Blockierung aufheben", "Sblocca"]),
    ("Ignore", ["Ignorer", "Ignorar", "Ignorar", "Ignorieren", "Ignora"]),
    ("Unignore", ["Ne plus ignorer", "Dejar de ignorar", "Parar de ignorar", "Nicht mehr ignorieren", "Non ignorare più"]),
    ("Pin", ["Épingler", "Fijar", "Fixar", "Anpinnen", "Fissa"]),
    ("Unpin", ["Désépingler", "Desfijar", "Desafixar", "Lösen", "Rimuovi fissato"]),
    ("Invite to Group DM", ["Inviter dans un groupe privé", "Invitar a MD grupal", "Convidar para MD em grupo", "In Gruppen-DN einladen", "Invita in MD di gruppo"]),
    ("Copy User ID", ["Copier l'identifiant de l'utilisateur", "Copiar ID de usuario", "Copiar ID do usuário", "Benutzer-ID kopieren", "Copia ID utente"]),
    ("Leave Group", ["Quitter le groupe", "Abandonar grupo", "Sair do grupo", "Gruppe verlassen", "Lascia gruppo"]),
    // Voice.
    ("Voice Connected", ["Vocal connecté", "Voz conectada", "Voz conectada", "Sprachverbindung hergestellt", "Vocale connessa"]),
    ("Disconnect", ["Se déconnecter", "Desconectar", "Desconectar", "Trennen", "Disconnetti"]),
    ("Mute", ["Rendre muet", "Silenciar", "Silenciar", "Stummschalten", "Silenzia"]),
    ("Unmute", ["Réactiver le micro", "Activar micrófono", "Ativar microfone", "Stummschaltung aufheben", "Riattiva microfono"]),
    ("Deafen", ["Mettre en sourdine", "Ensordecer", "Desativar áudio", "Ausgabe stummschalten", "Silenzia audio"]),
    ("Undeafen", ["Réactiver le son", "Dejar de ensordecer", "Ativar áudio", "Ausgabe wieder aktivieren", "Riattiva audio"]),
    ("Server Mute", ["Rendre muet sur le serveur", "Silenciar en el servidor", "Silenciar no servidor", "Auf dem Server stummschalten", "Silenzia nel server"]),
    ("Server Deafen", ["Mettre en sourdine sur le serveur", "Ensordecer en el servidor", "Desativar áudio no servidor", "Auf dem Server taub schalten", "Silenzia audio nel server"]),
    ("Voice Settings", ["Paramètres vocaux", "Ajustes de voz", "Configurações de voz", "Spracheinstellungen", "Impostazioni voce"]),
    ("Voice & Video Settings", ["Paramètres voix et vidéo", "Ajustes de voz y vídeo", "Configurações de voz e vídeo", "Sprach- & Videoeinstellungen", "Impostazioni voce e video"]),
    ("Input Device", ["Périphérique d'entrée", "Dispositivo de entrada", "Dispositivo de entrada", "Eingabegerät", "Dispositivo di input"]),
    ("Output Device", ["Périphérique de sortie", "Dispositivo de salida", "Dispositivo de saída", "Ausgabegerät", "Dispositivo di output"]),
    ("Input Profile", ["Profil d'entrée", "Perfil de entrada", "Perfil de entrada", "Eingabeprofil", "Profilo di input"]),
    ("Listen to Microphone", ["Écouter le micro", "Escuchar el micrófono", "Ouvir o microfone", "Mikrofon anhören", "Ascolta il microfono"]),
    ("Grid View", ["Vue en grille", "Vista de cuadrícula", "Visualização em grade", "Rasteransicht", "Vista a griglia"]),
    ("Show Non-Video Participants", ["Afficher les participants sans vidéo", "Mostrar participantes sin vídeo", "Mostrar participantes sem vídeo", "Teilnehmer ohne Video anzeigen", "Mostra partecipanti senza video"]),
    ("Watch Stream", ["Regarder le stream", "Ver transmisión", "Assistir transmissão", "Stream ansehen", "Guarda lo stream"]),
    ("Stop Watching", ["Arrêter de regarder", "Dejar de ver", "Parar de assistir", "Nicht mehr ansehen", "Smetti di guardare"]),
    ("Stream Volume", ["Volume du stream", "Volumen de la transmisión", "Volume da transmissão", "Stream-Lautstärke", "Volume dello stream"]),
    ("Full Screen", ["Plein écran", "Pantalla completa", "Tela cheia", "Vollbild", "Schermo intero"]),
    ("Exit Full Screen", ["Quitter le plein écran", "Salir de pantalla completa", "Sair da tela cheia", "Vollbild beenden", "Esci da schermo intero"]),
    // Chat and lists.
    ("Friends", ["Amis", "Amigos", "Amigos", "Freunde", "Amici"]),
    ("Online", ["En ligne", "En línea", "Online", "Online", "Online"]),
    ("Offline", ["Hors ligne", "Desconectado", "Offline", "Offline", "Offline"]),
    ("You do not have permission to send messages in this channel.", [
        "Tu n'as pas la permission d'envoyer des messages dans ce salon.",
        "No tienes permiso para enviar mensajes en este canal.",
        "Você não tem permissão para enviar mensagens neste canal.",
        "Du hast keine Berechtigung, in diesem Kanal Nachrichten zu senden.",
        "Non hai il permesso di inviare messaggi in questo canale.",
    ]),
    // Common.
    ("Cancel", ["Annuler", "Cancelar", "Cancelar", "Abbrechen", "Annulla"]),
    ("Save", ["Enregistrer", "Guardar", "Salvar", "Speichern", "Salva"]),
    ("Done", ["Terminé", "Listo", "Concluído", "Fertig", "Fatto"]),
    ("Reset", ["Réinitialiser", "Restablecer", "Redefinir", "Zurücksetzen", "Ripristina"]),
    ("Submit", ["Envoyer", "Enviar", "Enviar", "Absenden", "Invia"]),
    ("Close", ["Fermer", "Cerrar", "Fechar", "Schließen", "Chiudi"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_written_the_way_each_language_writes_them() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let styles = ["December 5, 2026", "5 December 2026", "5 décembre 2026", "5 de diciembre de 2026", "5 de dezembro de 2026", "5. Dezember 2026", "5 dicembre 2026"];
        for (style, want) in styles.iter().enumerate() {
            assert_eq!(date_long_in(style, d), *want);
        }
    }

    #[test]
    fn labels_follow_the_language_and_fall_back_to_english() {
        // (tr's pieces, so the app-wide language other tests see stays English.)
        let tr = |locale: &str, en: &'static str| tr_in(lang_index(locale), en);
        assert_eq!(tr("fr", "Mark as Read"), "Marquer comme lu");
        assert_eq!(tr("fr", "Not in the table"), "Not in the table");
        assert_eq!(tr("es-419", "Reply"), "Responder");
        assert_eq!(tr("es-ES", "Reply"), "Responder");
        assert_eq!(tr("pt-BR", "Friends"), "Amigos");
        assert_eq!(tr("de", "Cancel"), "Abbrechen");
        assert_eq!(tr("ja", "Reply"), "Reply", "a language with no table: English");
        assert_eq!(tr("en-US", "Reply"), "Reply");
    }

    #[test]
    fn every_row_is_translated_once() {
        for table in TABLES {
            let mut seen = std::collections::HashSet::new();
            for (en, t) in table {
                assert!(seen.insert(*en), "{en} twice in one table");
                assert!(t.iter().all(|s| !s.trim().is_empty()), "{en} has an empty translation");
            }
        }
    }

    #[test]
    fn placeholders_survive_translation() {
        // Each translation keeps exactly the placeholders of its English.
        let names = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string())).collect();
            v.sort();
            v
        };
        for (en, t) in TABLES.iter().flat_map(|t| t.iter()) {
            for tr in t {
                assert_eq!(names(en), names(tr), "placeholders differ: {en} / {tr}");
            }
        }
        assert_eq!(trf("{n} members", &[("n", &3)]), "3 members");
    }
}
