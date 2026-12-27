<?php

namespace App\Scheduler;

use App\Repository\LoanRepository;
use Psr\Clock\ClockInterface;
use Symfony\Component\DependencyInjection\Attribute\Autowire;
use Symfony\Component\Mailer\MailerInterface;
use Symfony\Component\Mime\Email;
use Symfony\Component\Scheduler\Attribute\AsCronTask;

#[AsCronTask('0 7 * * *', timezone: 'Europe/Copenhagen')]
class RemindReaders
{
    public function __construct(
        private LoanRepository $loans,
        private ClockInterface $clock,
        private MailerInterface $mailer,
        #[Autowire(param: 'library.sender')] private string $sender,
    ) {
    }

    public function __invoke(): void
    {
        foreach ($this->loans->late($this->clock->now()) as $loan) {
            $this->mailer->send((new Email())
                ->from($this->sender)
                ->to($loan->reader)
                ->subject('Your book is late')
                ->text("Please return book {$loan->bookId}."));
        }
    }
}
