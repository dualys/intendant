// @generated automatically by Diesel CLI.

diesel::table! {
    conversations (id) {
        id -> Int8,
        title -> Nullable<Text>,
        is_private -> Bool,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    memories (id) {
        id -> Int8,
        project_id -> Nullable<Int8>,
        content -> Text,
        is_private -> Bool,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    messages (id) {
        id -> Int8,
        conversation_id -> Int8,
        role -> Text,
        content -> Text,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    notification_settings (id) {
        id -> Int2,
        night_notifications_enabled -> Bool,
        min_interval_minutes -> Int4,
    }
}

diesel::table! {
    projects (id) {
        id -> Int8,
        name -> Text,
        description -> Nullable<Text>,
        status -> Text,
        is_private -> Bool,
        due_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    quarterly_goals (id) {
        id -> Int8,
        project_id -> Int8,
        year -> Int4,
        quarter -> Int2,
        content -> Text,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
    }
}

diesel::table! {
    reminders (id) {
        id -> Int8,
        project_id -> Nullable<Int8>,
        task_id -> Nullable<Int8>,
        message -> Text,
        scheduled_at -> Timestamptz,
        sent_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    tasks (id) {
        id -> Int8,
        project_id -> Nullable<Int8>,
        title -> Text,
        description -> Nullable<Text>,
        status -> Text,
        priority -> Int2,
        is_private -> Bool,
        due_at -> Nullable<Timestamptz>,
        completed_at -> Nullable<Timestamptz>,
        created_at -> Timestamptz,
        updated_at -> Timestamptz,
        carry_day_offset -> Nullable<Int2>,
    }
}

diesel::joinable!(memories -> projects (project_id));
diesel::joinable!(messages -> conversations (conversation_id));
diesel::joinable!(quarterly_goals -> projects (project_id));
diesel::joinable!(reminders -> projects (project_id));
diesel::joinable!(reminders -> tasks (task_id));
diesel::joinable!(tasks -> projects (project_id));

diesel::allow_tables_to_appear_in_same_query!(
    conversations,
    memories,
    messages,
    notification_settings,
    projects,
    quarterly_goals,
    reminders,
    tasks,
);
