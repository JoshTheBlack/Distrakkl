# What's new

## 2.0.0

Distrakkl has been rewritten from the ground up. Your shows, history, rankings, shared pages and settings come along; the README says how to move.

### Signing in
- **No more passwords.** You sign in with a passkey, or through your own sign-in provider if your administrator has set one up. An old password works once, to set up the new way. Administrators can switch to a provider and back under Admin, Signing in. If a device can't make a passkey, a one-time link can sign you in without one. An administrator can also connect someone's account at the provider by hand. Your account page links to your own page at the provider, where you look after your passkeys.
- **Invitations** are made from inside the app, which lists who hasn't joined yet, sends an invitation again or cancels it.
- **Signing up through Discord,** if your sign-in provider offers it. You start with your nickname and picture from there, and can change both, or fetch your current Discord picture later from your account page, which shows the pictures you have at Discord, Trakt and Simkl. A **Sign up** button on the sign-in page takes people straight there.

### Calendar
- **Filter by anything:** genre, language, country, network, age rating, status, kind of show, rating, keyword and service. The filters open beside the calendar, which changes as you press + or −, and say how many titles each choice hides. Every press is kept, and Undo takes it back.
- **No more doubles.** When a show comes back as a new one, some services list its new season under the old show too. That second one is left out.
- **Watching and Hide** on every title. Watching puts it on your Distrakt, and films on Intend to watch.
- **See what is new.** When titles have appeared on a month, a button at the edge of the screen lists them. Point at one for its card, press it for the details, and mark or hide it right there. A title you mark leaves the list for good, and the rest stay until you press Got it.
- **Share** beside the calendar: shared pages, their preview pictures and calendars for other apps, all in one panel that can be made wider.
- **Send titles to Sonarr, Radarr or Seerr** from their cards, which say what each server has already.
- **Subscribe** to any calendar from Google Calendar, Apple Calendar or Outlook.

### Distrakt
- **A Backlog** for what you aren't ready to drop but won't get to soon. It opens beside the month, as does Upcoming, and stays out of your posts. Drag titles in and out, or use Manage on a title, which also has Abandon and Remove. Watching an episode brings a show back by itself.
- **Mark completed** under Manage, or by dragging, for a season whose episodes don't add up. It can be taken back.
- **Done is done.** When services number a season differently, one that has you down for every episode is enough.
- **Every list in reach.** Links down the side go to each one. Lists beside each other are equally tall, and long ones scroll.
- **Write posts your way.** Choose what goes in each post and how a line looks, and share that layout with others.
- **Posts link to their own month** on your shared page, even when you send them early.
- **Long posts are split** to fit Discord's limit.
- **See where services disagree.** A dot on each show says whether Trakt or Simkl knows it and has the same count.
- **Your watchlist** at Trakt, Simkl or TMDB can follow what you mark as watching.

### Ranker
- **Several lists on a board,** each with tiers of its own that you drag into order. What a list offers is chosen beside the board, which changes as you press.
- **History** beside the board shows what you took off in the last 30 days. What went together can be put back together.
- **Pick several at once** with Ctrl and Shift, as in a list of files, and drag them together.
- **Add titles** without leaving the board, and change which season is ranked from its poster.
- **Help me rank** finds a title's place with a few questions. On a phone you swipe, and the one that wins wears the crown.
- **Rank one tier.** Drop a pile of titles in a tier, press Rank on it, and answer which is better until they're in order. Nothing leaves the tier, and you can stop and carry on later.
- **Start from your ratings** at Trakt, Simkl or TMDB.
- **Wider pictures of a ranking,** with up to 20 columns and a podium that grows from 3 to 5 or 10. The export page says how many columns make one the shape of a screen, which keeps a long ranking readable in Discord.

### Webhooks
- **Tell other apps** when you mark something as watching, stop, hide or finish it, or when something new appears on a calendar. Paste in the address the other app gives you, under Account, Connections.
- **Discord and Slack get the whole card:** the poster, what it is about, when it is on, ratings, network, genres and links. For any other app you can write yourself what is sent.
- **Take back a mistake.** What you mark waits 5 seconds before it is sent, or as long as you like.
- **Turn a webhook off for a while** with its switch, without losing how it is set up.

### Emails
- **Ask for your week or your posts by email,** if your administrator has set up email.
- **Your week in pictures:** the days at a glance, what stands out, and what each episode is about.
- **Every email looks like Distrakkl,** with a plain version for programs that prefer one.
- **Administrators can see what was emailed.** The activity log says when an invitation or a link went out or why it couldn't, and a mail server that turns the app away shows up under Admin.

### On your phone
- **Install it as an app.** In Chrome, choose Add to home screen and then Install. On an iPhone, use Share and then Add to Home Screen. It opens without the browser around it.

### For those who run it
- **Smaller and faster:** a 20 MB image that needs about 15 MB of memory.
- **PostgreSQL, MySQL and MariaDB** work as well as SQLite, and uploads can go to S3 storage.
- **An API** that can do everything the pages can.
- **See which build is running** at the bottom of Admin, Overview, at `/version`, and in the labels of the image.
