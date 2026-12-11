import { PageBody, PageHeader } from "@/components/app/page-header";
import { requireUser } from "@/server/session";
import { Profile } from "./profile";

export const metadata = { title: "Profile" };

export default async function ProfilePage() {
  const s = await requireUser();
  return (
    <>
      <PageHeader title="Profile and security" />
      <PageBody>
        <Profile user={{ name: s.user.name, email: s.user.email, image: s.user.image ?? "", createdAt: s.user.createdAt.toISOString() }} currentSession={s.session.id} />
      </PageBody>
    </>
  );
}
