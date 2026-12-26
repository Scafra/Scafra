<?php

namespace App\Listeners;

use App\Events\BookLent;
use App\Mail\LoanConfirmed;
use Illuminate\Contracts\Queue\ShouldQueueAfterCommit;
use Illuminate\Support\Facades\Mail;

class ConfirmLoan implements ShouldQueueAfterCommit
{
    public function handle(BookLent $event): void
    {
        Mail::to($event->loan->reader)->send(new LoanConfirmed($event->book, $event->loan));
    }
}
