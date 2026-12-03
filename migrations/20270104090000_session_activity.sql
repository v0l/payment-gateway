alter table account_session
    add column last_seen timestamp null default null,
    add column ip varchar(45) null,
    add column user_agent varchar(255) null;
