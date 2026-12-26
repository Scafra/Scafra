<?php

namespace App\Console\Commands;

use App\Models\Loan;
use Illuminate\Console\Command;
use Illuminate\Support\Facades\Mail;

class RemindReaders extends Command
{
    protected $signature = 'library:remind';

    protected $description = 'Writes to readers with late books';

    public function handle(): void
    {
        $late = Loan::where('returned', false)->where('due', '<', now())->orderBy('id');
        foreach ($late->lazy() as $loan) {
            Mail::raw(
                "Please return book {$loan->book_id}.",
                fn ($mail) => $mail->to($loan->reader)->subject('Your book is late'),
            );
        }
    }
}
