-- まとまりの照合値（SHA-256 の初めの8バイト）。つながるたびに、すべての文書のものを返すので、残すときに計算しておく。
alter table fuminel.batches add column mark bytea
  generated always as (substr(sha256(bytes), 1, 8)) stored;

-- 変更のまとまりを残し、番号と、そのあとの使用量を返す。番号は `push` と同じ。
create function fuminel.push_counted(
  an_account uuid, a_doc bigint, a_device bigint, a_count bigint, some_bytes bytea,
  out new_seq bigint, out now_used bigint
) language plpgsql set search_path = '' as $$
begin
  new_seq := fuminel.push(an_account, a_doc, a_device, a_count, some_bytes);
  select used into now_used from fuminel.accounts where id = an_account;
end $$;

-- 承認を断ったログイン。取り消しても、配り終えた印は期限まで本物に見えるので、覚えておく。
create table fuminel.denied (
  account uuid not null references fuminel.accounts on delete cascade,
  -- ログインの番号の SHA-256
  login bytea not null,
  at timestamptz not null default now(),
  primary key (account, login)
);
alter table fuminel.denied enable row level security;

-- 外した記録を、新しいものから決まった数だけ残すのに使う。
alter table fuminel.removed add column at timestamptz not null default now();

revoke all on all functions in schema fuminel from public;
