-- クラウドの置き場。中身はどれも端末で封をしたもので、サーバーにもデータベースにも読めない。
--
-- Supabase が外に出す public とは別の schema に置き、どの表も外からは触れないようにする。

revoke all on schema fuminel from public;

create table fuminel.accounts (
  -- Supabase の利用者の番号（auth.users.id）
  id uuid primary key,
  -- 復元コードを知っていることを確かめる公開の鍵と、復元コードで包んだ主鍵
  recovery_public bytea not null,
  recovery_wrapped bytea not null,
  used bigint not null default 0,
  space bigint not null default 100000000,
  created_at timestamptz not null default now()
);

-- 承認済みの端末
create table fuminel.devices (
  account uuid not null references fuminel.accounts on delete cascade,
  id bigint not null,
  public bytea not null,
  label text not null,
  seen_at timestamptz not null default now(),
  primary key (account, id)
);

-- 文書。0 は本棚、ほかは作品
create table fuminel.docs (
  account uuid not null references fuminel.accounts on delete cascade,
  id bigint not null,
  -- いちばん新しい変更の番号
  head bigint not null default 0,
  -- 部分は、この番号までの変更を当てたもの
  base bigint not null default 0,
  -- `base` のときの、すべての部分の目録。端末で封をしてある
  manifest bytea not null default '',
  primary key (account, id)
);

-- 端末ごとの、最後に受け取ったまとまりの番号。同じものを2度残さないために使う
create table fuminel.senders (
  account uuid not null,
  doc bigint not null,
  device bigint not null,
  count bigint not null,
  primary key (account, doc, device),
  foreign key (account, doc) references fuminel.docs on delete cascade
);

-- 変更のまとまり
create table fuminel.batches (
  account uuid not null,
  doc bigint not null,
  seq bigint not null,
  device bigint not null,
  count bigint not null,
  bytes bytea not null,
  primary key (account, doc, seq),
  foreign key (account, doc) references fuminel.docs on delete cascade
);

-- 中身の部分。消えた部分も、離れていた端末に伝えるために、中身を空にして残す
create table fuminel.parts (
  account uuid not null,
  doc bigint not null,
  tag bytea not null,
  -- この部分を替えたときの番号
  seq bigint not null,
  bytes bytea,
  primary key (account, doc, tag),
  foreign key (account, doc) references fuminel.docs on delete cascade
);

-- 封をした中身はもう縮まない
alter table fuminel.batches alter column bytes set storage external;
alter table fuminel.parts alter column bytes set storage external;

alter table fuminel.accounts enable row level security;
alter table fuminel.devices enable row level security;
alter table fuminel.docs enable row level security;
alter table fuminel.senders enable row level security;
alter table fuminel.batches enable row level security;
alter table fuminel.parts enable row level security;

-- 変更のまとまりを残し、番号を返す。1回のやり取りで済ませる。
-- 番号が続きでなければ -1、容量を超えるなら -2。
create function fuminel.push(
  an_account uuid, a_doc bigint, a_device bigint, a_count bigint, some_bytes bytea
) returns bigint language plpgsql set search_path = '' as $$
declare
  size bigint := octet_length(some_bytes);
  last bigint;
  new_seq bigint;
begin
  perform 1 from fuminel.accounts
    where id = an_account and used + size <= space for update;
  if not found then return -2; end if;

  select s.count into last from fuminel.senders s
    where s.account = an_account and s.doc = a_doc and s.device = a_device;
  if a_count <> coalesce(last, 0) + 1 then return -1; end if;

  insert into fuminel.docs as d (account, id, head) values (an_account, a_doc, 1)
    on conflict (account, id) do update set head = d.head + 1
    returning head into new_seq;
  insert into fuminel.senders as s (account, doc, device, count)
    values (an_account, a_doc, a_device, a_count)
    on conflict (account, doc, device) do update set count = excluded.count;
  insert into fuminel.batches (account, doc, seq, device, count, bytes)
    values (an_account, a_doc, new_seq, a_device, a_count, some_bytes);
  update fuminel.accounts set used = used + size where id = an_account;
  return new_seq;
end $$;

-- 部分を、new_base 番までの変更を当てたものに替え、もう要らない変更を消す。
-- ほかの端末が先に替えていたら -1、容量を超えるなら -2、替えたら 0。
create function fuminel.compact(
  an_account uuid, a_doc bigint, old_base bigint, new_base bigint, tags bytea[], contents bytea[],
  new_manifest bytea
) returns bigint language plpgsql set search_path = '' as $$
declare
  before bigint;
  after bigint;
begin
  perform 1 from fuminel.accounts where id = an_account for update;
  perform 1 from fuminel.docs
    where account = an_account and id = a_doc
      and base = old_base and new_base > old_base and new_base <= head
    for update;
  if not found then return -1; end if;

  select octet_length(d.manifest) into before from fuminel.docs d
    where d.account = an_account and d.id = a_doc;
  before := before + (select coalesce(sum(octet_length(p.bytes)), 0) from fuminel.parts p
    where p.account = an_account and p.doc = a_doc and p.tag = any (tags));
  before := before + (select coalesce(sum(octet_length(b.bytes)), 0) from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq <= new_base);
  select coalesce(sum(octet_length(c)), 0) + octet_length(new_manifest) into after
    from unnest(contents) c;

  -- 減る分には、いっぱいでも受け付ける。
  update fuminel.accounts set used = used - before + after
    where id = an_account and (after <= before or used - before + after <= space);
  if not found then return -2; end if;

  insert into fuminel.parts (account, doc, tag, seq, bytes)
    select an_account, a_doc, n.tag, new_base, n.bytes from unnest(tags, contents) as n (tag, bytes)
    -- 初めから無いものは、消えたことを伝えなくてよい。
    where n.bytes is not null or exists (select 1 from fuminel.parts p
      where p.account = an_account and p.doc = a_doc and p.tag = n.tag)
    on conflict (account, doc, tag) do update set seq = excluded.seq, bytes = excluded.bytes;
  delete from fuminel.batches b
    where b.account = an_account and b.doc = a_doc and b.seq <= new_base;
  update fuminel.docs set base = new_base, manifest = new_manifest where account = an_account and id = a_doc;
  return 0;
end $$;

revoke all on all functions in schema fuminel from public;
