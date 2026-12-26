<?php

namespace App\MessageHandler;

use App\Message\BookLent;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\Mailer\MailerInterface;
use Symfony\Component\Messenger\Attribute\AsMessageHandler;
use Symfony\Component\Mime\Email;

#[AsMessageHandler]
class ConfirmLoan
{
    public function __construct(
        private MailerInterface $mailer,
        #[Autowire(param: 'library.sender')] private string $sender,
    ) {
    }

    public function __invoke(BookLent $lent): void
    {
        $this->mailer->send((new Email())
            ->from($this->sender)
            ->to($lent->reader)
            ->subject("You borrowed {$lent->title}")
            ->text("Bring it back before {$lent->due->format('Y-m-d')}."));
    }
}
