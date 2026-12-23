-- Supabase の利用者を消したら、クラウドの中身も消す。消えた利用者の、まだ切れていない印では作り直せない。
--
-- 前からある、利用者のいない行は、確かめずに残す（not valid）。新しい行と、これから消す利用者には効く。
alter table fuminel.accounts add constraint accounts_owner
  foreign key (id) references auth.users (id) on delete cascade not valid;
