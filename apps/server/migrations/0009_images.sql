-- 資料に入れる画像。中身は置き場（apps/server/src/storage.rs）にあり、ここには番号と大きさだけを残す。
create table fuminel.images (
  -- アカウントが消えたあとも、置き場から消し終えるまで行を残すので、外部キーにしない
  account uuid not null,
  -- 初めに入れた文書と、その中での番号
  doc bigint not null,
  id bigint not null,
  size bigint not null,
  -- 上げ終えて、大きさを確かめた
  kept boolean not null default false,
  -- もう使わない。使用量に数えず、置き場から消えたら行も消す
  gone boolean not null default false,
  -- 上げるアドレスを最後に渡した時刻
  at timestamptz not null default now(),
  primary key (account, doc, id)
);
create index images_left on fuminel.images (at) where gone or not kept;

-- 初めに入れた文書のほかに、画像を使っている文書。画像がまだ届いていないこともある
create table fuminel.image_uses (
  account uuid not null references fuminel.accounts on delete cascade,
  by_doc bigint not null,
  doc bigint not null,
  id bigint not null,
  primary key (account, by_doc, doc, id)
);
create index image_uses_of on fuminel.image_uses (account, doc, id);

alter table fuminel.images enable row level security;
alter table fuminel.image_uses enable row level security;

-- 使用量は size + total - folded + images。
create or replace view fuminel.ledger as
  select d.account, d.id as doc, d.erased, d.base, d.size, d.folded,
         octet_length(d.manifest)::bigint as manifest,
         coalesce(b.seq, d.base) as head,
         coalesce(b.total, d.folded) as total,
         coalesce(b.mark, d.base_mark) as mark,
         (select coalesce(sum(i.size + 256), 0) from fuminel.images i
           where i.account = d.account and i.doc = d.id and not i.gone)::bigint
         + (select count(*) * 256 from fuminel.image_uses u
             where u.account = d.account and u.by_doc = d.id) as images
    from fuminel.docs d
    left join lateral (select b.seq, b.total, b.mark from fuminel.batches b
                        where b.account = d.account and b.doc = d.id
                        order by b.seq desc limit 1) b on true;

-- 文書を完全に消す。離れていた端末が送り直しても戻らないように、行だけを残す。画像は、ほかに使っている文書が
-- 無ければ、もう使わないことにする。
create or replace function fuminel.erase(an_account uuid, a_doc bigint)
  returns void language plpgsql set search_path = '' as $$
begin
  update fuminel.docs set erased = true, base = 0, manifest = '', base_mark = null, size = 256,
    folded = 0 where account = an_account and id = a_doc;
  delete from fuminel.batches b where b.account = an_account and b.doc = a_doc;
  delete from fuminel.parts p where p.account = an_account and p.doc = a_doc;
  delete from fuminel.senders s where s.account = an_account and s.doc = a_doc;
  delete from fuminel.image_uses u where u.account = an_account and u.by_doc = a_doc;
  update fuminel.images i set gone = true
    where i.account = an_account and not i.gone
      and exists (select 1 from fuminel.docs d
        where d.account = an_account and d.id = i.doc and d.erased)
      and not exists (select 1 from fuminel.image_uses u
        where u.account = an_account and u.doc = i.doc and u.id = i.id);
end $$;

-- アカウントが消えたら、画像も使わないことにする。ログインの側で利用者を消したときも同じ。
create function fuminel.drop_images() returns trigger language plpgsql set search_path = '' as $$
begin
  update fuminel.images set gone = true where account = old.id;
  return null;
end $$;
create trigger drop_images after delete on fuminel.accounts
  for each row execute function fuminel.drop_images();

revoke all on all functions in schema fuminel from public;
